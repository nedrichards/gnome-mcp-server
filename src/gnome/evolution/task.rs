use std::{str::FromStr, time::Duration};

use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    content::Component, open_task_list_source, read_calendar_records, select_sources, SourceType,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub summary: Option<String>,
    pub description: Option<String>,
    pub due_date: Option<Timestamp>,
    pub completed_date: Option<Timestamp>,
    pub status: String,
    pub uid: String,
    pub start_date: Option<Timestamp>,
    pub priority: Option<u32>,
    pub categories: Vec<String>,
    pub percent_complete: Option<u32>,
    pub created: Option<Timestamp>,
    pub last_modified: Option<Timestamp>,
    pub location: Option<String>,
    pub url: Option<String>,
    pub class: Option<String>, // PUBLIC/PRIVATE/CONFIDENTIAL
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Open,
    Completed,
    Cancelled,
    All,
}

impl TaskStatus {
    fn predicate(self) -> &'static str {
        match self {
            Self::Open => {
                r#"(and (not (contains? "status" "COMPLETED")) (not (contains? "status" "CANCELLED")))"#
            }
            Self::Completed => r#"(contains? "status" "COMPLETED")"#,
            Self::Cancelled => r#"(contains? "status" "CANCELLED")"#,
            Self::All => "#t",
        }
    }

    fn matches(self, task: &Task) -> bool {
        let completed = task.status.eq_ignore_ascii_case("COMPLETED");
        let cancelled = task.status.eq_ignore_ascii_case("CANCELLED");
        match self {
            Self::Open => !completed && !cancelled,
            Self::Completed => completed,
            Self::Cancelled => cancelled,
            Self::All => true,
        }
    }
}

#[derive(Clone, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct TaskList {
    uid: String,
    name: String,
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskMatch {
    task_list: TaskList,
    uid: String,
    summary: Option<String>,
    #[schemars(with = "Option<String>")]
    due_date: Option<Timestamp>,
    status: String,
    percent_complete: Option<u32>,
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskListFailure {
    task_list: TaskList,
    error: String,
}

#[derive(Default)]
pub struct TaskSearch {
    pub tasks: Vec<TaskMatch>,
    pub matched: usize,
    pub task_lists_read: usize,
    pub unreadable_records: usize,
    pub failures: Vec<TaskListFailure>,
}

impl Task {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    pub fn is_completed(&self) -> bool {
        self.status == "COMPLETED"
    }

    pub fn is_cancelled(&self) -> bool {
        self.status == "CANCELLED"
    }

    /// Fetch all tasks from Evolution Data Server with filtering options
    pub async fn all(
        include_completed: bool,
        include_cancelled: bool,
        due_within_days: u32,
    ) -> Result<Vec<Task>> {
        let connection = zbus::Connection::session().await?;
        let sources = crate::gnome::evolution::get_evolution_sources(&connection).await?;
        let mut all_tasks = Vec::new();

        for (_source_path, (info, _proxy)) in sources {
            if matches!(
                info.source_type,
                crate::gnome::evolution::SourceType::TaskList { .. }
            ) {
                let (task_list_path, bus_name) =
                    crate::gnome::evolution::open_task_list_source(&connection, &info.uid).await?;
                if let Ok(tasks) = Self::fetch_from_source(
                    &connection,
                    &task_list_path,
                    &bus_name,
                    include_completed,
                    include_cancelled,
                    due_within_days,
                )
                .await
                {
                    all_tasks.extend(tasks);
                }
            }
        }

        Ok(all_tasks)
    }

    pub async fn search(
        selector: &str,
        status: TaskStatus,
        due_range: Option<(Timestamp, Timestamp)>,
        limit: usize,
    ) -> Result<TaskSearch> {
        let connection = zbus::connection::Builder::session()
            .method_timeout(Duration::from_secs(10))
            .build()
            .await
            .context("Could not connect to Evolution Data Server")?;
        Self::search_on_connection(&connection, selector, status, due_range, limit).await
    }

    async fn search_on_connection(
        connection: &zbus::Connection,
        selector: &str,
        status: TaskStatus,
        due_range: Option<(Timestamp, Timestamp)>,
        limit: usize,
    ) -> Result<TaskSearch> {
        let lists = select_sources(connection, selector, "task list", |kind| {
            matches!(kind, SourceType::TaskList { .. })
        })
        .await?;
        let query = task_query(status, due_range);
        let mut search = TaskSearch::default();

        for source in lists {
            let task_list = TaskList {
                uid: source.uid,
                name: source.display_name,
            };
            let records = async {
                let (path, bus) = open_task_list_source(connection, &task_list.uid)
                    .await
                    .context("Could not open task list")?;
                read_calendar_records(connection, &path, &bus, &query)
                    .await
                    .context("Could not read task list")
            }
            .await;
            match records {
                Ok(records) => {
                    search.task_lists_read += 1;
                    for record in records {
                        let Ok(task) = record.parse::<Task>() else {
                            search.unreadable_records += 1;
                            continue;
                        };
                        if !status.matches(&task) {
                            continue;
                        }
                        search.matched += 1;
                        search.tasks.push(TaskMatch {
                            task_list: task_list.clone(),
                            uid: task.uid,
                            summary: task.summary,
                            due_date: task.due_date,
                            status: task.status,
                            percent_complete: task.percent_complete,
                        });
                    }
                    search.tasks.sort_by(|a, b| {
                        (a.due_date.is_none(), a.due_date, &a.task_list.uid, &a.uid).cmp(&(
                            b.due_date.is_none(),
                            b.due_date,
                            &b.task_list.uid,
                            &b.uid,
                        ))
                    });
                    search.tasks.truncate(limit);
                }
                Err(error) => search.failures.push(TaskListFailure {
                    task_list,
                    error: error.to_string(),
                }),
            }
        }
        Ok(search)
    }

    /// Private helper to fetch tasks from a specific task list source
    async fn fetch_from_source(
        connection: &zbus::Connection,
        task_list_path: &str,
        bus_name: &str,
        include_completed: bool,
        include_cancelled: bool,
        due_within_days: u32,
    ) -> Result<Vec<Task>> {
        let mut tasks = Vec::new();

        let ical_objects =
            read_calendar_records(connection, task_list_path, bus_name, "#t").await?;
        let span = SignedDuration::from_secs(i64::from(due_within_days) * 86_400);
        let due_limit = Timestamp::now().saturating_add(span)?;

        for ical_data in ical_objects {
            if let Ok(task) = Task::from_str(&ical_data) {
                // Apply filtering
                if !include_completed && task.is_completed() {
                    continue;
                }
                if !include_cancelled && task.is_cancelled() {
                    continue;
                }

                // Filter by due date if configured
                if due_within_days > 0 && task.due_date.is_some_and(|date| date > due_limit) {
                    continue;
                }

                tasks.push(task);
            }
        }

        Ok(tasks)
    }
}

fn task_query(status: TaskStatus, due_range: Option<(Timestamp, Timestamp)>) -> String {
    let predicate = status.predicate();
    match due_range {
        Some((start, end)) => format!(
            r#"(and {predicate} (due-in-time-range? (make-time "{}") (make-time "{}")))"#,
            start.strftime("%Y%m%dT%H%M%SZ"),
            end.strftime("%Y%m%dT%H%M%SZ"),
        ),
        None => predicate.to_owned(),
    }
}

impl FromStr for Task {
    type Err = anyhow::Error;

    fn from_str(ical_data: &str) -> Result<Self, Self::Err> {
        let component = Component::parse(ical_data, "VTODO")?;

        Ok(Self {
            summary: component.text("SUMMARY"),
            description: component.text("DESCRIPTION"),
            due_date: component.timestamp("DUE"),
            completed_date: component.timestamp("COMPLETED"),
            status: component
                .text("STATUS")
                .unwrap_or_else(|| "NEEDS-ACTION".to_owned()),
            uid: component.text("UID").unwrap_or_default(),
            start_date: component.timestamp("DTSTART"),
            priority: component.number("PRIORITY"),
            categories: component.list("CATEGORIES"),
            percent_complete: component.number("PERCENT-COMPLETE"),
            created: component.timestamp("CREATED"),
            last_modified: component.timestamp("LAST-MODIFIED"),
            location: component.text("LOCATION"),
            url: component.text("URL"),
            class: component.text("CLASS"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCES: &str = "/org/gnome/evolution/dataserver/SourceManager";
    const TASKS: &str = "/org/gnome/evolution/dataserver/Tasks";

    struct Source(&'static str);

    #[zbus::interface(name = "org.gnome.evolution.dataserver.Source")]
    impl Source {
        #[zbus(property, name = "UID")]
        fn uid(&self) -> &str {
            self.0
        }

        #[zbus(property)]
        fn data(&self) -> String {
            format!(
                "[Data Source]\nEnabled=true\nDisplayName={}\n[Task List]\nBackendName=local",
                self.0
            )
        }
    }

    struct Factory;

    #[zbus::interface(name = "org.gnome.evolution.dataserver.CalendarFactory")]
    impl Factory {
        fn open_task_list(&self, uid: &str) -> zbus::fdo::Result<(String, String)> {
            if uid != "Work" {
                return Err(zbus::fdo::Error::Failed(
                    "Fixture list is unavailable".into(),
                ));
            }
            Ok((
                TASKS.into(),
                "org.gnome.evolution.dataserver.Calendar".into(),
            ))
        }
    }

    struct List;

    #[zbus::interface(name = "org.gnome.evolution.dataserver.Calendar")]
    impl List {
        fn open(&self) -> Vec<String> {
            vec![]
        }

        fn get_object_list(&self, query: &str) -> zbus::fdo::Result<Vec<String>> {
            if query != TaskStatus::Open.predicate() {
                return Err(zbus::fdo::Error::InvalidArgs("Expected open tasks".into()));
            }
            Ok(vec![
                "BEGIN:VTODO\nUID:undated\nEND:VTODO".into(),
                "BEGIN:VTODO\nUID:dated\nDUE:20241103T130000Z\nEND:VTODO".into(),
                "BEGIN:VTODO\nUID:completed\nSTATUS:COMPLETED\nEND:VTODO".into(),
                "invalid task".into(),
            ])
        }

        fn close(&self) {}
    }

    #[tokio::test]
    async fn searches_tasks_over_dbus_with_limits_and_partial_results() {
        let (server, client) =
            crate::test_support::peer_pair(zbus::fdo::ObjectManager, SOURCES).await;
        let objects = server.object_server();
        for name in ["Work", "Unavailable"] {
            objects
                .at(format!("{SOURCES}/{name}"), Source(name))
                .await
                .unwrap();
        }
        objects
            .at("/org/gnome/evolution/dataserver/CalendarFactory", Factory)
            .await
            .unwrap();
        objects.at(TASKS, List).await.unwrap();

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            Task::search_on_connection(&client, "*", TaskStatus::Open, None, 1),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result.task_lists_read, 1);
        assert_eq!(result.tasks.len(), 1);
        assert_eq!(result.tasks[0].uid, "dated");
        assert_eq!(result.matched, 2);
        assert_eq!(result.unreadable_records, 1);
        assert_eq!(result.failures[0].task_list.uid, "Unavailable");
    }

    #[test]
    fn combines_due_date_predicate_with_status_and_matches_task_status() {
        let start = "2024-11-03T00:00:00-04:00".parse().unwrap();
        let end = "2024-11-04T00:00:00-05:00".parse().unwrap();
        assert_eq!(
            task_query(TaskStatus::Completed, Some((start, end))),
            r#"(and (contains? "status" "COMPLETED") (due-in-time-range? (make-time "20241103T040000Z") (make-time "20241104T050000Z")))"#,
        );
        let completed: Task = "BEGIN:VTODO\nUID:completed\nSTATUS:COMPLETED\nEND:VTODO"
            .parse()
            .unwrap();
        let pending: Task = "BEGIN:VTODO\nUID:pending\nEND:VTODO".parse().unwrap();
        assert!(TaskStatus::Completed.matches(&completed));
        assert!(!TaskStatus::Open.matches(&completed));
        assert!(TaskStatus::Open.matches(&pending));
        assert!(TaskStatus::All.matches(&pending));
    }

    #[test]
    fn test_task_from_str_complete() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:test-task-123
SUMMARY:Test Task
DESCRIPTION:This is a test task
DUE:20240715T170000Z
STATUS:NEEDS-ACTION
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "test-task-123");
        assert_eq!(task.summary, Some("Test Task".to_string()));
        assert_eq!(task.description, Some("This is a test task".to_string()));
        assert!(task.due_date.is_some());
        assert_eq!(task.status, "NEEDS-ACTION");
        assert!(!task.is_completed());
        assert!(!task.is_cancelled());

        assert_eq!(task.to_json()["due_date"], "2024-07-15T17:00:00Z");
    }

    #[test]
    fn test_task_from_str_completed() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:completed-task
SUMMARY:Completed Task
STATUS:COMPLETED
COMPLETED:20240710T120000Z
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "completed-task");
        assert_eq!(task.status, "COMPLETED");
        assert!(task.is_completed());
        assert!(!task.is_cancelled());
        assert!(task.completed_date.is_some());
    }

    #[test]
    fn test_task_from_str_cancelled() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:cancelled-task
SUMMARY:Cancelled Task
STATUS:CANCELLED
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "cancelled-task");
        assert_eq!(task.status, "CANCELLED");
        assert!(!task.is_completed());
        assert!(task.is_cancelled());
    }

    #[test]
    fn test_task_from_str_default_status() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:default-status-task
SUMMARY:Default Status Task
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "default-status-task");
        assert_eq!(task.status, "NEEDS-ACTION");
        assert!(!task.is_completed());
        assert!(!task.is_cancelled());
    }

    #[test]
    fn test_task_from_str_error_invalid_ical() {
        let ical_data = r#"INVALID DATA"#;

        let result = Task::from_str(ical_data);
        assert!(result.is_err());
    }

    #[test]
    fn test_task_json_serialization() {
        let task = Task {
            uid: "test-123".to_string(),
            summary: Some("Test Summary".to_string()),
            description: None,
            due_date: None,
            completed_date: None,
            status: "NEEDS-ACTION".to_string(),
            start_date: None,
            priority: None,
            categories: vec![],
            percent_complete: None,
            created: None,
            last_modified: None,
            location: None,
            url: None,
            class: None,
        };

        let json = task.to_json();
        assert!(json.is_object());
        assert_eq!(json["uid"], "test-123");
        assert_eq!(json["summary"], "Test Summary");
        assert_eq!(json["status"], "NEEDS-ACTION");
        assert!(json["description"].is_null());
    }

    #[test]
    fn test_task_with_various_date_formats() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:various-dates-task
SUMMARY:Task with Various Date Formats
DUE;TZID=America/New_York:20240710T235959
COMPLETED:20240711T080000Z
STATUS:COMPLETED
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "various-dates-task");
        assert!(task.due_date.is_some());
        assert!(task.completed_date.is_some());
        assert!(task.is_completed());
    }

    // Unicode and special character tests
    #[test]
    fn test_task_with_special_characters_and_symbols() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:special-chars-task
SUMMARY:Fix bug #12345 @urgent !!! & handle < > " ' characters
DESCRIPTION:Task involves: \n- HTML tags: <div class="test">\n- Quotes: "double" & 'single'\n- Symbols: @#$%^&*()+={}[]|\\:;?/>.<,~`
DUE:20240715T235959Z
CATEGORIES:Urgent,Bug,Development
LOCATION:Development Office
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "special-chars-task");
        assert_eq!(
            task.summary,
            Some("Fix bug #12345 @urgent !!! & handle < > \" ' characters".to_string())
        );
        assert!(task.description.as_ref().unwrap().contains("HTML tags"));
        assert!(task
            .description
            .as_ref()
            .unwrap()
            .contains("\"double\" & 'single'"));
        assert!(task.description.as_ref().unwrap().contains("@#$%^&*()"));

        // Test categories field that now works
        assert_eq!(task.categories.len(), 3);
        assert!(task.categories.iter().any(|value| value == "Urgent"));
        assert!(task.categories.iter().any(|value| value == "Bug"));
        assert!(task.categories.iter().any(|value| value == "Development"));

        // Test location field that now works
        assert_eq!(task.location, Some("Development Office".to_string()));
    }

    #[test]
    fn test_task_with_all_fields() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VTODO
UID:extended-task-123
SUMMARY:Extended Task
DESCRIPTION:Task with categories and start date
DTSTART:20240710T090000Z
DUE:20240715T170000Z
CATEGORIES:Work,Important
STATUS:IN-PROCESS
PRIORITY:2
PERCENT-COMPLETE:25
CREATED:20240701T080000Z
LAST-MODIFIED:20240705T120000Z
LOCATION:Office Building A
URL:https://example.com/task
CLASS:PRIVATE
END:VTODO
END:VCALENDAR"#;

        let task = Task::from_str(ical_data).unwrap();

        assert_eq!(task.uid, "extended-task-123");
        assert_eq!(task.summary, Some("Extended Task".to_string()));
        assert!(task.start_date.is_some());
        assert!(task.due_date.is_some());
        assert_eq!(task.categories.len(), 2);
        assert!(task.categories.iter().any(|value| value == "Work"));
        assert!(task.categories.iter().any(|value| value == "Important"));
        assert_eq!(task.status, "IN-PROCESS");

        // Test all the additional fields that should work
        assert_eq!(task.priority, Some(2));
        assert_eq!(task.percent_complete, Some(25));
        assert!(task.created.is_some());
        assert!(task.last_modified.is_some());
        assert_eq!(task.location, Some("Office Building A".to_string()));
        assert_eq!(task.url, Some("https://example.com/task".to_string()));
        assert_eq!(task.class, Some("PRIVATE".to_string()));
    }
}
