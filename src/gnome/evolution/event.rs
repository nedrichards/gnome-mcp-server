use std::{str::FromStr, time::Duration};

use anyhow::{Context, Result};
use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    content::Component, get_evolution_sources, open_calendar_source, select_sources, SourceType,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub summary: Option<String>,
    pub description: Option<String>,
    pub start_time: Option<Timestamp>,
    pub end_time: Option<Timestamp>,
    pub uid: String,
    pub location: Option<String>,
    pub categories: Vec<String>,
    pub priority: Option<u32>,
    pub organizer: Option<String>,
    pub attendees: Vec<String>,
    pub status: Option<String>,
    pub transparency: Option<String>, // OPAQUE/TRANSPARENT
    pub class: Option<String>,        // PUBLIC/PRIVATE/CONFIDENTIAL
    pub created: Option<Timestamp>,
    pub last_modified: Option<Timestamp>,
    pub url: Option<String>,
    pub rrule: Option<String>, // Recurrence rule
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarSource {
    uid: String,
    name: String,
}

#[derive(Debug, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarMatch {
    calendar: CalendarSource,
    uid: String,
    summary: Option<String>,
    #[schemars(with = "Option<String>")]
    start_time: Option<Timestamp>,
    #[schemars(with = "Option<String>")]
    end_time: Option<Timestamp>,
    location: Option<String>,
    recurrence_rule: Option<String>,
}

#[derive(Debug, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarFailure {
    calendar: CalendarSource,
    error: String,
}

#[derive(Debug, Default, Serialize)]
pub struct EventSearch {
    pub events: Vec<CalendarMatch>,
    pub matched: usize,
    pub calendars_read: usize,
    pub failures: Vec<CalendarFailure>,
    pub unreadable_records: usize,
}

struct CalendarRecords {
    events: Vec<Event>,
    unreadable: usize,
}

impl Event {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// Fetch all calendar events from Evolution Data Server within the
    /// specified time range
    pub async fn all(start_time: Timestamp, end_time: Timestamp) -> Result<Vec<Event>> {
        let connection = zbus::Connection::session().await?;

        // Step 1: Get managed objects from SourceManager
        let sources = get_evolution_sources(&connection).await?;

        // Step 2: Find calendar sources and get their events
        let mut all_events = Vec::new();

        for (_source_path, (info, _proxy)) in sources {
            if matches!(info.source_type, SourceType::Calendar { .. }) {
                let (calendar_path, bus_name) =
                    open_calendar_source(&connection, &info.uid).await?;
                if let Ok(records) = Self::fetch_from_source(
                    &connection,
                    &calendar_path,
                    &bus_name,
                    start_time,
                    end_time,
                )
                .await
                {
                    all_events.extend(records.events);
                }
            }
        }

        Ok(all_events)
    }

    pub async fn search(
        selector: &str,
        start: Timestamp,
        end: Timestamp,
        limit: usize,
    ) -> Result<EventSearch> {
        let connection = zbus::connection::Builder::session()
            .method_timeout(Duration::from_secs(10))
            .build()
            .await
            .context("Could not connect to Evolution Data Server")?;
        Self::search_on_connection(&connection, selector, start, end, limit).await
    }

    async fn search_on_connection(
        connection: &zbus::Connection,
        selector: &str,
        start: Timestamp,
        end: Timestamp,
        limit: usize,
    ) -> Result<EventSearch> {
        let calendars = select_sources(connection, selector, "calendar", |kind| {
            matches!(kind, SourceType::Calendar { .. })
        })
        .await?;

        let mut search = EventSearch::default();
        for source in calendars {
            let calendar = CalendarSource {
                uid: source.uid,
                name: source.display_name,
            };
            let records = async {
                let (path, bus) = open_calendar_source(connection, &calendar.uid)
                    .await
                    .context("Could not open calendar")?;
                Self::fetch_from_source(connection, &path, &bus, start, end)
                    .await
                    .context("Could not read calendar")
            }
            .await;

            match records {
                Ok(records) => {
                    search.calendars_read += 1;
                    search.unreadable_records += records.unreadable;
                    search.matched += records.events.len();
                    search
                        .events
                        .extend(records.events.into_iter().map(|event| CalendarMatch {
                            calendar: calendar.clone(),
                            uid: event.uid,
                            summary: event.summary,
                            start_time: event.start_time,
                            end_time: event.end_time,
                            location: event.location,
                            recurrence_rule: event.rrule,
                        }));
                    search.events.sort_by(|a, b| {
                        (
                            a.start_time.is_none(),
                            a.start_time,
                            &a.calendar.uid,
                            &a.uid,
                        )
                            .cmp(&(
                                b.start_time.is_none(),
                                b.start_time,
                                &b.calendar.uid,
                                &b.uid,
                            ))
                    });
                    search.events.truncate(limit);
                }
                Err(error) => search.failures.push(CalendarFailure {
                    calendar,
                    error: error.to_string(),
                }),
            }
        }
        Ok(search)
    }

    /// Private helper to fetch events from a specific calendar source
    async fn fetch_from_source(
        connection: &zbus::Connection,
        calendar_path: &str,
        bus_name: &str,
        start_time: Timestamp,
        end_time: Timestamp,
    ) -> Result<CalendarRecords> {
        let sexp_query = format!(
            r#"(occur-in-time-range? (make-time "{}") (make-time "{}"))"#,
            start_time.strftime("%Y%m%dT%H%M%SZ"),
            end_time.strftime("%Y%m%dT%H%M%SZ")
        );

        let ical_objects =
            super::read_calendar_records(connection, calendar_path, bus_name, &sexp_query).await?;

        let events: Vec<_> = ical_objects
            .iter()
            .filter_map(|data| data.parse().ok())
            .collect();
        Ok(CalendarRecords {
            unreadable: ical_objects.len() - events.len(),
            events,
        })
    }
}

impl FromStr for Event {
    type Err = anyhow::Error;

    fn from_str(ical_data: &str) -> Result<Self, Self::Err> {
        let component = Component::parse(ical_data, "VEVENT")?;

        Ok(Self {
            summary: component.text("SUMMARY"),
            description: component.text("DESCRIPTION"),
            start_time: component.timestamp("DTSTART"),
            end_time: component.timestamp("DTEND"),
            uid: component.text("UID").unwrap_or_default(),
            location: component.text("LOCATION"),
            categories: component.list("CATEGORIES"),
            priority: component.number("PRIORITY"),
            organizer: component.text("ORGANIZER"),
            attendees: component.texts("ATTENDEE"),
            status: component.text("STATUS"),
            transparency: component.text("TRANSP"),
            class: component.text("CLASS"),
            created: component.timestamp("CREATED"),
            last_modified: component.timestamp("LAST-MODIFIED"),
            url: component.text("URL"),
            rrule: component.text("RRULE"),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    use super::*;

    const PATH: &str = "/org/gnome/evolution/dataserver/Calendar";
    const INTERFACE: &str = "org.gnome.evolution.dataserver.Calendar";
    const JULY_QUERY: &str =
        r#"(occur-in-time-range? (make-time "20240710T000000Z") (make-time "20240711T000000Z"))"#;
    const DST_QUERY: &str =
        r#"(occur-in-time-range? (make-time "20241103T040000Z") (make-time "20241104T050000Z"))"#;

    struct CalendarFixture {
        open: Arc<AtomicBool>,
        query: &'static str,
        records: Vec<String>,
    }

    #[zbus::interface(name = "org.gnome.evolution.dataserver.Calendar")]
    impl CalendarFixture {
        fn open(&self) -> Vec<String> {
            self.open.store(true, Ordering::Relaxed);
            vec![]
        }

        fn get_object_list(&self, query: &str) -> zbus::fdo::Result<Vec<String>> {
            if !self.open.load(Ordering::Relaxed) {
                return Err(zbus::fdo::Error::Failed("Calendar is closed".into()));
            }
            if query != self.query {
                return Err(zbus::fdo::Error::InvalidArgs("Unexpected query".into()));
            }
            Ok(self.records.clone())
        }

        fn close(&self) {
            self.open.store(false, Ordering::Relaxed);
        }
    }

    #[tokio::test]
    async fn reads_events_from_an_open_calendar_over_dbus() {
        let open = Arc::new(AtomicBool::new(false));
        let fixture = CalendarFixture {
            open: open.clone(),
            query: JULY_QUERY,
            records: vec![
                "BEGIN:VEVENT\r\nUID:fixture\r\nDTSTART:20240710T100000Z\r\nEND:VEVENT\r\n".into(),
            ],
        };
        let (_server, client) = crate::test_support::peer_pair(fixture, PATH).await;
        let events = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            Event::fetch_from_source(
                &client,
                PATH,
                INTERFACE,
                "2024-07-10T00:00:00Z".parse().unwrap(),
                "2024-07-11T00:00:00Z".parse().unwrap(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(events.events.len(), 1);
        assert_eq!(events.events[0].uid, "fixture");
        assert_eq!(
            events.events[0].to_json()["start_time"],
            "2024-07-10T10:00:00Z"
        );
        assert!(!open.load(Ordering::Relaxed));
    }

    struct SourceFixture {
        uid: &'static str,
        name: &'static str,
        enabled: bool,
    }

    #[zbus::interface(name = "org.gnome.evolution.dataserver.Source")]
    impl SourceFixture {
        #[zbus(property, name = "UID")]
        fn uid(&self) -> &str {
            self.uid
        }

        #[zbus(property)]
        fn data(&self) -> String {
            format!(
                "[Data Source]\nDisplayName={}\nEnabled={}\n[Calendar]\nBackendName=local",
                self.name, self.enabled
            )
        }
    }

    struct FactoryFixture;

    #[zbus::interface(name = "org.gnome.evolution.dataserver.CalendarFactory")]
    impl FactoryFixture {
        fn open_calendar(&self, uid: &str) -> zbus::fdo::Result<(String, String)> {
            let object = match uid {
                "primary" => PATH,
                "empty" => "/org/gnome/evolution/dataserver/CalendarEmpty",
                _ => {
                    return Err(zbus::fdo::Error::Failed(
                        "Fixture calendar is unavailable".into(),
                    ))
                }
            };
            Ok((object.into(), INTERFACE.into()))
        }
    }

    #[tokio::test]
    async fn searches_selected_calendar_and_keeps_partial_results_bounded() {
        const MANAGER: &str = "/org/gnome/evolution/dataserver/SourceManager";
        let (server, client) =
            crate::test_support::peer_pair(zbus::fdo::ObjectManager, MANAGER).await;
        let objects = server.object_server();
        for (uid, name, enabled) in [
            ("primary", "Work", true),
            ("failed", "Unavailable", true),
            ("empty", "Empty", true),
            ("disabled", "Disabled", false),
        ] {
            objects
                .at(
                    format!("{MANAGER}/{uid}"),
                    SourceFixture { uid, name, enabled },
                )
                .await
                .unwrap();
        }
        objects
            .at(
                "/org/gnome/evolution/dataserver/CalendarFactory",
                FactoryFixture,
            )
            .await
            .unwrap();
        objects.at(PATH, CalendarFixture {
            open: Arc::new(AtomicBool::new(false)),
            query: DST_QUERY,
            records: vec![
                "BEGIN:VEVENT\nUID:later\nDTSTART:20241103T150000Z\nEND:VEVENT".into(),
                "BEGIN:VEVENT\nUID:weekly\nDTSTART:20241027T150000Z\nRRULE:FREQ=WEEKLY\nEND:VEVENT".into(),
                "this is not a calendar record".into(),
            ],
        }).await.unwrap();
        objects
            .at(
                "/org/gnome/evolution/dataserver/CalendarEmpty",
                CalendarFixture {
                    open: Arc::new(AtomicBool::new(false)),
                    query: DST_QUERY,
                    records: vec![],
                },
            )
            .await
            .unwrap();

        let start = "2024-11-03T00:00:00-04:00".parse().unwrap();
        let end = "2024-11-04T00:00:00-05:00".parse().unwrap();
        let client = &client;
        let search = |selector, limit| async move {
            tokio::time::timeout(
                Duration::from_secs(5),
                Event::search_on_connection(client, selector, start, end, limit),
            )
            .await
            .unwrap()
        };
        let selected = search("Work", 1).await.unwrap();
        assert_eq!(selected.calendars_read, 1);
        assert_eq!(selected.matched, 2);
        assert_eq!(selected.events.len(), 1);
        assert_eq!(selected.events[0].uid, "weekly");
        assert_eq!(
            selected.events[0].recurrence_rule.as_deref(),
            Some("FREQ=WEEKLY")
        );
        assert_eq!(selected.unreadable_records, 1);
        assert!(selected.failures.is_empty());

        let all = search("*", 100).await.unwrap();
        assert_eq!(all.calendars_read, 2);
        assert_eq!(all.failures.len(), 1);
        assert_eq!(all.failures[0].calendar.uid, "failed");
        assert_eq!(all.events.len(), 2);
        assert!(search("empty", 1).await.unwrap().events.is_empty());
        assert!(search("Disabled", 1).await.is_err());
    }

    #[test]
    fn test_event_from_str_complete() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:test-event-123
DTSTART:20240710T100000Z
DTEND:20240710T110000Z
SUMMARY:Test Event
DESCRIPTION:This is a test event
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "test-event-123");
        assert_eq!(event.summary, Some("Test Event".to_string()));
        assert_eq!(event.description, Some("This is a test event".to_string()));
        assert_eq!(event.to_json()["start_time"], "2024-07-10T10:00:00Z");
        assert_eq!(event.to_json()["end_time"], "2024-07-10T11:00:00Z");
    }

    #[test]
    fn test_event_from_str_minimal() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:minimal-event
DTSTART:20240710T100000Z
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "minimal-event");
        assert_eq!(event.summary, None);
        assert_eq!(event.description, None);
        assert!(event.start_time.is_some());
        assert_eq!(event.end_time, None);
    }

    #[test]
    fn test_event_from_str_empty_fields() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:empty-fields-event
DTSTART:20240710T100000Z
SUMMARY:
DESCRIPTION:
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "empty-fields-event");
        assert_eq!(event.summary, None);
        assert_eq!(event.description, None);
    }

    #[test]
    fn test_event_from_str_error_no_components() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
END:VCALENDAR"#;

        let result = Event::from_str(ical_data);
        assert!(result.is_err());
    }

    #[test]
    fn test_event_from_str_error_invalid_ical() {
        let ical_data = r#"INVALID DATA"#;

        let result = Event::from_str(ical_data);
        assert!(result.is_err());
    }

    #[test]
    fn test_event_json_serialization() {
        let event = Event {
            uid: "test-123".to_string(),
            summary: Some("Test Summary".to_string()),
            description: None,
            start_time: None,
            end_time: None,
            location: None,
            categories: vec![],
            priority: None,
            organizer: None,
            attendees: vec![],
            status: None,
            transparency: None,
            class: None,
            created: None,
            last_modified: None,
            url: None,
            rrule: None,
        };

        let json = event.to_json();
        assert!(json.is_object());
        assert_eq!(json["uid"], "test-123");
        assert_eq!(json["summary"], "Test Summary");
        assert!(json["description"].is_null());
    }

    // DateTime edge case tests
    #[test]
    fn test_event_with_different_timezone_formats() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:timezone-event
DTSTART;TZID=America/New_York:20240710T140000
DTEND;TZID=America/New_York:20240710T150000
SUMMARY:Timezone Test Event
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "timezone-event");
        assert_eq!(event.summary, Some("Timezone Test Event".to_string()));
        assert_eq!(event.to_json()["start_time"], "2024-07-10T18:00:00Z");
        assert_eq!(event.to_json()["end_time"], "2024-07-10T19:00:00Z");
    }

    #[test]
    fn test_standalone_event_with_folded_text_and_alarm() {
        let event: Event = concat!(
            "BEGIN:VEVENT\r\n",
            "UID:standalone\r\n",
            "SUMMARY:Design\r\n  review\r\n",
            "DESCRIPTION:Two lines\\nKeep the comma\\, and semicolon\\;\r\n",
            "CATEGORIES:Design\\, review,Work\r\n",
            "BEGIN:VALARM\r\nDESCRIPTION:Alarm text\r\nEND:VALARM\r\n",
            "RRULE:FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=-1\r\n",
            "END:VEVENT\r\n",
        )
        .parse()
        .unwrap();

        assert_eq!(event.summary.as_deref(), Some("Design review"));
        assert_eq!(
            event.description.as_deref(),
            Some("Two lines\nKeep the comma, and semicolon;")
        );
        assert_eq!(event.categories, ["Design, review", "Work"]);
        assert_eq!(
            event.rrule.as_deref(),
            Some("FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=-1")
        );
    }

    #[test]
    fn test_event_with_date_only() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:date-only-event
DTSTART;VALUE=DATE:20240710
SUMMARY:All Day Event
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "date-only-event");
        assert_eq!(event.summary, Some("All Day Event".to_string()));

        assert_eq!(event.to_json()["start_time"], "2024-07-10T00:00:00Z");
    }

    #[test]
    fn test_event_with_malformed_dates() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:malformed-date-event
DTSTART:INVALID-DATE
DTEND:20240710T110000Z
SUMMARY:Event with bad start date
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "malformed-date-event");
        assert_eq!(event.summary, Some("Event with bad start date".to_string()));
        assert!(event.start_time.is_none());
        assert!(event.end_time.is_some());
    }

    // Unicode and special character tests
    #[test]
    fn test_event_with_unicode_characters() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:unicode-event-123
DTSTART:20240710T100000Z
DTEND:20240710T110000Z
SUMMARY:Meeting with José María Aznar in café 北京
DESCRIPTION:Discussing 中文 project with François and Müller. Price: €500.
LOCATION:Café 北京, Paris
CATEGORIES:Business,International
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "unicode-event-123");
        assert_eq!(
            event.summary,
            Some("Meeting with José María Aznar in café 北京".to_string())
        );
        assert_eq!(
            event.description,
            Some("Discussing 中文 project with François and Müller. Price: €500.".to_string())
        );

        // Test location field that now works
        assert_eq!(event.location, Some("Café 北京, Paris".to_string()));

        // Test categories field that now works
        assert_eq!(event.categories.len(), 2);
        assert!(event.categories.iter().any(|value| value == "Business"));
        assert!(event
            .categories
            .iter()
            .any(|value| value == "International"));
    }

    #[test]
    fn test_whitespace_and_newline_handling() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:whitespace-event
DTSTART:20240710T100000Z
DTEND:20240710T110000Z
SUMMARY:  Event with lots of   spaces
DESCRIPTION:Multi-line\ndescription with\ttabs and\r\ncarriage returns.\n\nDouble newlines too.
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "whitespace-event");
        // The parser should preserve the whitespace as-is
        assert_eq!(
            event.summary,
            Some("  Event with lots of   spaces".to_string())
        );
        assert!(event.description.as_ref().unwrap().contains("Multi-line"));
        assert!(event.description.as_ref().unwrap().contains("tabs"));

        // Location field is now supported but not present in this test data
        assert_eq!(event.location, None);
    }

    #[test]
    fn test_escape_sequences_and_special_ical_chars() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:escaped-event
DTSTART:20240710T100000Z
DTEND:20240710T110000Z
SUMMARY:Event with "quotes" and \backslashes\
DESCRIPTION:Testing: \\backslash\, \;semicolon\, \,comma\, and \nnewline
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "escaped-event");
        assert!(event.summary.as_ref().unwrap().contains("\"quotes\""));
        assert!(event.summary.as_ref().unwrap().contains("backslashes"));
        assert!(event.description.as_ref().unwrap().contains("\\backslash"));
        assert!(event.description.as_ref().unwrap().contains(";semicolon"));

        // Location field is now supported but not present in this test data
        assert_eq!(event.location, None);
    }

    #[test]
    fn test_event_with_all_fields() {
        let ical_data = r#"BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Test//Test//EN
BEGIN:VEVENT
UID:extended-event-123
DTSTART:20240710T100000Z
DTEND:20240710T110000Z
SUMMARY:Extended Event
DESCRIPTION:Event with location and categories
LOCATION:Conference Room A
CATEGORIES:Business,Meeting
PRIORITY:3
ORGANIZER:MAILTO:organizer@example.com
ATTENDEE:MAILTO:attendee1@example.com
ATTENDEE:MAILTO:attendee2@example.com
STATUS:CONFIRMED
TRANSP:OPAQUE
CLASS:PUBLIC
CREATED:20240701T080000Z
LAST-MODIFIED:20240705T120000Z
URL:https://example.com/event
RRULE:FREQ=WEEKLY;COUNT=4
END:VEVENT
END:VCALENDAR"#;

        let event = Event::from_str(ical_data).unwrap();

        assert_eq!(event.uid, "extended-event-123");
        assert_eq!(event.summary, Some("Extended Event".to_string()));
        assert_eq!(event.location, Some("Conference Room A".to_string()));
        assert_eq!(event.categories.len(), 2);
        assert!(event.categories.iter().any(|value| value == "Business"));
        assert!(event.categories.iter().any(|value| value == "Meeting"));

        // Test all the additional fields that should work
        assert_eq!(event.priority, Some(3));
        assert_eq!(
            event.organizer,
            Some("MAILTO:organizer@example.com".to_string())
        );
        assert_eq!(event.attendees.len(), 2);
        assert!(event
            .attendees
            .iter()
            .any(|value| value == "MAILTO:attendee1@example.com"));
        assert!(event
            .attendees
            .iter()
            .any(|value| value == "MAILTO:attendee2@example.com"));
        assert_eq!(event.status, Some("CONFIRMED".to_string()));
        assert_eq!(event.transparency, Some("OPAQUE".to_string()));
        assert_eq!(event.class, Some("PUBLIC".to_string()));
        assert!(event.created.is_some());
        assert!(event.last_modified.is_some());
        assert_eq!(event.url, Some("https://example.com/event".to_string()));
        assert_eq!(event.rrule, Some("FREQ=WEEKLY;COUNT=4".to_string()));
    }
}
