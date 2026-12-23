use std::str::FromStr;

use anyhow::{Context, Result};
use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::content::{normalize_legacy_vcard, Component};

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ContactDetail {
    Email,
    Phone,
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContactMatch {
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    emails: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phones: Option<Vec<String>>,
}

pub struct ContactSearch {
    pub contacts: Vec<ContactMatch>,
    pub matched: usize,
    pub unreadable_records: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub full_name: Option<String>,
    pub name: Option<String>,
    pub nickname: Option<String>,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub impp: Vec<String>,
    pub addresses: Vec<String>,
    pub birthday: Option<Timestamp>,
    pub anniversary: Option<Timestamp>,
    pub organization: Option<String>,
    pub title: Option<String>,
    pub role: Option<String>,
    pub urls: Vec<String>,
    pub categories: Vec<String>,
    pub related: Vec<String>,
    pub gender: Option<String>,
    pub language: Option<String>,
    pub timezone: Option<String>,
    pub geo: Option<String>,
    pub note: Option<String>,
    pub uid: String,
}

impl Contact {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// Fetch all contacts from Evolution Data Server with filtering options
    pub async fn all(email_only: bool) -> Result<Vec<Contact>> {
        let connection = zbus::Connection::session().await?;
        let sources = crate::gnome::evolution::get_evolution_sources(&connection).await?;
        let mut all_contacts = Vec::new();

        for (_source_path, (info, _proxy)) in sources {
            if matches!(
                info.source_type,
                crate::gnome::evolution::SourceType::AddressBook { .. }
            ) {
                let (address_book_path, bus_name) =
                    crate::gnome::evolution::open_address_book_source(&connection, &info.uid)
                        .await?;
                if let Ok(contacts) =
                    Self::fetch_from_source(&connection, &address_book_path, &bus_name, email_only)
                        .await
                {
                    all_contacts.extend(contacts);
                }
            }
        }

        Ok(all_contacts)
    }

    /// Private helper to fetch contacts from a specific address book source
    async fn fetch_from_source(
        connection: &zbus::Connection,
        address_book_path: &str,
        bus_name: &str,
        email_only: bool,
    ) -> Result<Vec<Contact>> {
        let mut contacts = Vec::new();

        let contact_strings = address_book_records(
            connection,
            address_book_path,
            bus_name,
            r#"(contains "x-evolution-any-field" "")"#,
        )
        .await?;

        for contact_data in contact_strings {
            if let Ok(contact) = Contact::from_str(&contact_data) {
                // Apply configuration filtering
                if email_only && contact.emails.is_empty() {
                    continue;
                }
                contacts.push(contact);
            }
        }

        Ok(contacts)
    }
}

pub async fn search(
    book: &str,
    query: &str,
    detail: Option<ContactDetail>,
    limit: usize,
) -> Result<ContactSearch> {
    let connection = zbus::Connection::session()
        .await
        .context("Connect to Evolution Data Server")?;
    search_on_bus(&connection, book, query, detail, limit).await
}

async fn search_on_bus(
    connection: &zbus::Connection,
    book: &str,
    query: &str,
    detail: Option<ContactDetail>,
    limit: usize,
) -> Result<ContactSearch> {
    let source = super::select_sources(connection, book, "address book", |kind| {
        matches!(kind, super::SourceType::AddressBook { .. })
    })
    .await?
    .pop()
    .context("Select an Evolution address book")?;
    let (path, bus) = super::open_address_book_source(connection, &source.uid)
        .await
        .context("Open the selected Evolution address book")?;
    let records = address_book_records(connection, &path, &bus, &contact_query(query))
        .await
        .context("Search the selected Evolution address book")?;
    let mut contacts = Vec::new();
    let mut matched = 0;
    let mut unreadable_records = 0;
    for record in records {
        let Ok(card) = Component::parse(&normalize_legacy_vcard(&record), "VCARD") else {
            unreadable_records += 1;
            continue;
        };
        matched += 1;
        if contacts.len() < limit {
            contacts.push(ContactMatch {
                name: card.text("FN").or_else(|| card.text("NICKNAME")),
                emails: matches!(detail, Some(ContactDetail::Email)).then(|| card.texts("EMAIL")),
                phones: matches!(detail, Some(ContactDetail::Phone)).then(|| card.texts("TEL")),
            });
        }
    }
    Ok(ContactSearch {
        contacts,
        matched,
        unreadable_records,
    })
}

fn contact_query(query: &str) -> String {
    // Evolution uses double-quoted S-expression strings with backslash escaping.
    let query = query
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\'', "\\'");
    format!(r#"(or (contains "full_name" "{query}") (contains "email" "{query}"))"#)
}

async fn address_book_records(
    connection: &zbus::Connection,
    path: &str,
    bus: &str,
    query: &str,
) -> Result<Vec<String>> {
    let proxy = zbus::Proxy::new(
        connection,
        bus,
        path,
        "org.gnome.evolution.dataserver.AddressBook",
    )
    .await?;
    super::read_source_records(&proxy, "GetContactList", query).await
}

impl FromStr for Contact {
    type Err = anyhow::Error;

    fn from_str(vcard_data: &str) -> Result<Self, Self::Err> {
        let component = Component::parse(&normalize_legacy_vcard(vcard_data), "VCARD")?;
        let name = component.structured("N").next();
        let organization = component.structured("ORG").next();

        Ok(Self {
            full_name: component.text("FN"),
            name,
            nickname: component.list("NICKNAME").into_iter().next(),
            emails: component.texts("EMAIL"),
            phones: component.texts("TEL"),
            impp: component.texts("IMPP"),
            addresses: component.structured("ADR").collect(),
            birthday: component.timestamp("BDAY"),
            anniversary: component.timestamp("ANNIVERSARY"),
            organization,
            title: component.text("TITLE"),
            role: component.text("ROLE"),
            urls: component.texts("URL"),
            categories: component.list("CATEGORIES"),
            related: component.texts("RELATED"),
            gender: component.text("GENDER"),
            language: component.text("LANG"),
            timezone: component.text("TZ"),
            geo: component.text("GEO"),
            note: component.text("NOTE"),
            uid: component.text("UID").unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use serde_json::json;

    const BOOK: &str = "org.gnome.evolution.dataserver.AddressBook";
    const PATH: &str = "/org/gnome/evolution/dataserver/FixtureBook";
    const QUERY: &str = r#"O'Neil "A" \B"#;
    const FILTER: &str =
        r#"(or (contains "full_name" "O\'Neil \"A\" \\B") (contains "email" "O\'Neil \"A\" \\B"))"#;

    struct Source;

    #[zbus::interface(name = "org.gnome.evolution.dataserver.Source")]
    impl Source {
        #[zbus(property, name = "UID")]
        fn uid(&self) -> &str {
            "local"
        }

        #[zbus(property)]
        fn data(&self) -> &str {
            "[Data Source]\nDisplayName=Personal\nEnabled=true\n[Address Book]\nBackendName=local"
        }
    }

    struct Factory;

    #[zbus::interface(name = "org.gnome.evolution.dataserver.AddressBookFactory")]
    impl Factory {
        fn open_address_book(&self, uid: &str) -> (String, String) {
            assert_eq!(uid, "local");
            (PATH.into(), BOOK.into())
        }
    }

    #[derive(Default)]
    struct Book {
        open: bool,
    }

    #[zbus::interface(name = "org.gnome.evolution.dataserver.AddressBook")]
    impl Book {
        fn open(&mut self) -> Vec<String> {
            assert!(!self.open);
            self.open = true;
            Vec::new()
        }

        fn get_contact_list(&self, query: &str) -> Vec<String> {
            assert!(self.open);
            assert_eq!(query, FILTER);
            vec![
                "BEGIN:VCARD\nVERSION:3.0\nFN:Fixture Person\nEMAIL:fixture@example.com\nTEL:+12025550123\nNOTE:private\nEND:VCARD".into(),
                "BEGIN:VCARD\nVERSION:3.0\nFN:Another Fixture\nEND:VCARD".into(),
                "Invalid card".into(),
            ]
        }

        fn close(&mut self) {
            assert!(self.open);
            self.open = false;
        }
    }

    #[tokio::test]
    async fn searches_one_address_book_and_projects_only_requested_fields() {
        const MANAGER: &str = "/org/gnome/evolution/dataserver/SourceManager";
        let (server, client) =
            crate::test_support::peer_pair(zbus::fdo::ObjectManager, MANAGER).await;
        let objects = server.object_server();
        objects
            .at(format!("{MANAGER}/Local"), Source)
            .await
            .unwrap();
        objects
            .at(
                "/org/gnome/evolution/dataserver/AddressBookFactory",
                Factory,
            )
            .await
            .unwrap();
        objects.at(PATH, Book::default()).await.unwrap();

        let search = search_on_bus(&client, "Personal", QUERY, None, 1)
            .await
            .unwrap();
        assert_eq!(search.matched, 2);
        assert_eq!(search.unreadable_records, 1);
        assert_eq!(json!(search.contacts), json!([{"name": "Fixture Person"}]));

        let search = search_on_bus(&client, "local", QUERY, Some(ContactDetail::Email), 1)
            .await
            .unwrap();
        assert_eq!(
            json!(search.contacts),
            json!([{"name": "Fixture Person", "emails": ["fixture@example.com"]}])
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_contact_from_str_complete() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:test-contact-123
FN:John Doe
N:Doe;John;;;
EMAIL:john@example.com
TEL:+1-555-123-4567
ORG:Test Company
TITLE:Software Engineer
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "test-contact-123");
        assert_eq!(contact.full_name, Some("John Doe".to_string()));
        assert_eq!(contact.name, Some("Doe;John;;;".to_string()));
        assert_eq!(contact.emails, vec!["john@example.com"]);
        assert_eq!(contact.phones, vec!["+1-555-123-4567"]);
        assert_eq!(contact.organization, Some("Test Company".to_string()));
        assert_eq!(contact.title, Some("Software Engineer".to_string()));
    }

    #[test]
    fn test_contact_from_str_minimal() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:minimal-contact
FN:Jane Smith
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "minimal-contact");
        assert_eq!(contact.full_name, Some("Jane Smith".to_string()));
        assert_eq!(contact.name, None);
        assert!(contact.emails.is_empty());
        assert!(contact.phones.is_empty());
    }

    #[test]
    fn test_contact_from_str_empty_fields() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:empty-fields-contact
FN:
N:
EMAIL:
TEL:
ORG:
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "empty-fields-contact");
        assert_eq!(contact.full_name, None);
        assert_eq!(contact.name, None);
        assert!(contact.emails.is_empty());
        assert!(contact.phones.is_empty());
        assert_eq!(contact.organization, None);
    }

    #[test]
    fn test_contact_from_str_error_invalid_vcard() {
        let vcard_data = r#"INVALID DATA"#;

        let result = Contact::from_str(vcard_data);
        assert!(result.is_err());
    }

    #[test]
    fn test_grouped_vcard_fields_and_dates() {
        let contact: Contact = concat!(
            "BEGIN:VCARD\r\nVERSION:4.0\r\n",
            "item1.email;TYPE=\"work,voice\":jane@example.org\r\n",
            "N:Doe;Jane;;;\r\n",
            "ADR:;;One\\; Two;London;;;UK\r\n",
            "BDAY:19900115\r\n",
            "ANNIVERSARY:20150620T010203+0100\r\n",
            "END:VCARD\r\n",
        )
        .parse()
        .unwrap();

        assert_eq!(contact.emails, ["jane@example.org"]);
        assert_eq!(contact.name.as_deref(), Some("Doe;Jane;;;"));
        assert_eq!(contact.addresses, [";;One; Two;London;;;UK"]);
        assert_eq!(contact.to_json()["birthday"], "1990-01-15T00:00:00Z");
        assert_eq!(contact.to_json()["anniversary"], "2015-06-20T00:02:03Z");
    }

    #[test]
    fn test_legacy_vcard_transfer_encoding() {
        let contact: Contact = concat!(
            "BEGIN:VCARD\r\nVERSION:2.1\r\n",
            "FN;CHARSET=ISO-8859-1;ENCODING=QUOTED-PRINTABLE:Andr=E9=20=\r\n",
            "Garc=EDa\r\n",
            "TEL;HOME;VOICE:+1-555-0100\r\n",
            "NOTE;ENCODING=BASE64:SGVsbG8=\r\n",
            "END:VCARD\r\n",
        )
        .parse()
        .unwrap();

        assert_eq!(contact.full_name.as_deref(), Some("André García"));
        assert_eq!(contact.phones, ["+1-555-0100"]);
        assert_eq!(contact.note.as_deref(), Some("Hello"));
    }

    #[test]
    fn test_contact_json_serialization() {
        let contact = Contact {
            uid: "test-123".to_string(),
            full_name: Some("Test Person".to_string()),
            name: None,
            nickname: None,
            emails: vec!["test@example.com".to_string()],
            phones: vec![],
            impp: vec![],
            addresses: vec![],
            birthday: None,
            anniversary: None,
            organization: None,
            title: None,
            role: None,
            urls: vec![],
            categories: vec![],
            related: vec![],
            gender: None,
            language: None,
            timezone: None,
            geo: None,
            note: None,
        };

        let json = contact.to_json();
        assert!(json.is_object());
        assert_eq!(json["uid"], "test-123");
        assert_eq!(json["full_name"], "Test Person");
        assert_eq!(json["emails"], serde_json::json!(["test@example.com"]));
        assert!(json["name"].is_null());
    }

    // Multi-value field tests
    #[test]
    fn test_contact_with_multiple_emails_and_phones() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:multi-email-phone-contact
FN:Multi Contact Person
EMAIL;TYPE=WORK:work@example.com
EMAIL;TYPE=HOME:home@example.com
EMAIL:other@example.com
TEL;TYPE=WORK:+1-555-123-4567
TEL;TYPE=HOME:+1-555-987-6543
TEL;TYPE=CELL:+1-555-555-5555
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "multi-email-phone-contact");

        // Should capture all emails
        assert_eq!(contact.emails.len(), 3);
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "work@example.com"));
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "home@example.com"));
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "other@example.com"));

        // Should capture all phone numbers
        assert_eq!(contact.phones.len(), 3);
        assert!(contact
            .phones
            .iter()
            .any(|value| value == "+1-555-123-4567"));
        assert!(contact
            .phones
            .iter()
            .any(|value| value == "+1-555-987-6543"));
        assert!(contact
            .phones
            .iter()
            .any(|value| value == "+1-555-555-5555"));
    }

    #[test]
    fn test_contact_with_multiple_urls_and_categories() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:multi-url-category-contact
FN:Multi URL Category Person
URL:https://example.com
URL:https://company.com/profile
URL:https://personal-blog.com
CATEGORIES:Business
CATEGORIES:Personal,Friend
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        // Should capture all URLs
        assert_eq!(contact.urls.len(), 3);
        assert!(contact
            .urls
            .iter()
            .any(|value| value == "https://example.com"));
        assert!(contact
            .urls
            .iter()
            .any(|value| value == "https://company.com/profile"));
        assert!(contact
            .urls
            .iter()
            .any(|value| value == "https://personal-blog.com"));

        // Should capture all categories (might be flattened or separate)
        assert!(!contact.categories.is_empty());
        // Categories could be parsed as separate items or comma-separated
        // Let's just verify we got some categories
        assert!(contact.categories.len() >= 2);
    }

    #[test]
    fn test_contact_with_multiple_addresses() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:multi-address-contact
FN:Multi Address Person
ADR;TYPE=WORK:;;123 Work St;Business City;CA;12345;USA
ADR;TYPE=HOME:;;456 Home Ave;Residential City;NY;67890;USA
ADR;TYPE=OTHER:;;789 Other Rd;Third City;TX;54321;USA
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "multi-address-contact");

        // Should capture all addresses
        assert_eq!(contact.addresses.len(), 3);
        // Addresses are structured fields, so we just verify we got the right count
        // and that they're not empty
        for address in &contact.addresses {
            assert!(!address.is_empty());
        }
    }

    #[test]
    fn test_contact_with_empty_and_mixed_multi_values() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:mixed-multi-contact
FN:Mixed Values Person
EMAIL:valid@example.com
EMAIL:
EMAIL:another@example.com
TEL:+1-555-123-4567
TEL:
URL:https://valid.com
URL:
CATEGORIES:Valid,Category
CATEGORIES:
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "mixed-multi-contact");

        // Should only capture non-empty values
        assert_eq!(contact.emails.len(), 2);
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "valid@example.com"));
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "another@example.com"));

        assert_eq!(contact.phones.len(), 1);
        assert!(contact
            .phones
            .iter()
            .any(|value| value == "+1-555-123-4567"));

        assert_eq!(contact.urls.len(), 1);
        assert!(contact
            .urls
            .iter()
            .any(|value| value == "https://valid.com"));
    }

    #[test]
    fn test_contact_with_maximum_realistic_fields() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:maximum-contact
FN:Maximum Fields Person
N:Person;Maximum;Fields;Dr.;Jr.
NICKNAME:Max
ORG:Big Corporation;Engineering Department
TITLE:Senior Software Engineer
ROLE:Tech Lead
EMAIL;TYPE=WORK:max@company.com
EMAIL;TYPE=HOME:max@personal.com
EMAIL;TYPE=OTHER:max.person@example.org
EMAIL:maxfields@temp.com
EMAIL:contact@maxperson.dev
TEL;TYPE=WORK:+1-555-123-4567
TEL;TYPE=HOME:+1-555-987-6543
TEL;TYPE=CELL:+1-555-555-5555
TEL;TYPE=FAX:+1-555-111-2222
URL:https://maxperson.dev
URL:https://github.com/maxperson
URL:https://linkedin.com/in/maxperson
URL:https://company.com/team/max
CATEGORIES:Developer,Manager,OpenSource,Speaker
BDAY:1985-03-15T00:00:00Z
NOTE:Experienced software engineer with expertise in Rust and Python. Loves open source and public speaking.
LANG:en
LANG:es
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "maximum-contact");
        assert_eq!(contact.full_name, Some("Maximum Fields Person".to_string()));
        assert!(contact.name.is_some());
        assert_eq!(contact.nickname, Some("Max".to_string()));
        assert_eq!(
            contact.organization,
            Some("Big Corporation;Engineering Department".to_string())
        );
        assert_eq!(contact.title, Some("Senior Software Engineer".to_string()));
        assert_eq!(contact.role, Some("Tech Lead".to_string()));

        // Multiple emails
        assert_eq!(contact.emails.len(), 5);

        // Multiple phones
        assert_eq!(contact.phones.len(), 4);

        // Multiple URLs
        assert_eq!(contact.urls.len(), 4);

        // Categories
        assert!(!contact.categories.is_empty());

        // Optional fields should be populated
        assert!(contact.birthday.is_some());
        assert!(contact.note.is_some());

        // Verify birthday parsing
        assert_eq!(contact.to_json()["birthday"], "1985-03-15T00:00:00Z");
    }

    #[test]
    fn test_contact_with_various_date_fields() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:date-fields-contact
FN:Date Fields Person
BDAY:1990-01-15T00:00:00Z
ANNIVERSARY:2015-06-20T00:00:00Z
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "date-fields-contact");

        // Verify birthday parsing
        assert_eq!(contact.to_json()["birthday"], "1990-01-15T00:00:00Z");

        // Verify anniversary parsing
        assert!(contact.anniversary.is_some());
    }

    // Unicode and special character tests
    #[test]
    fn test_contact_with_international_names_and_addresses() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:international-contact
FN:François José María O'Connor-Smith
N:O'Connor-Smith;Français José María;;;
ORG:Société Internationale Müller & Håkansson Inc.
TITLE:Développeur Senior / シニア・デベロッパー
EMAIL:françois@müller-company.com
EMAIL:jose.maria@håkansson.no
TEL:+33-1-42-86-83-02
TEL:+47-22-12-34-56
ADR;TYPE=WORK:;;123 Rue de la Paix;Paris;Île-de-France;75001;France
ADR;TYPE=HOME:;;Østergade 45;København;Hovedstaden;1100;Danmark
URL:https://müller-håkansson.com
CATEGORIES:international,développeur,開発者
NOTE:Speaks français, english, español, 日本語, and norsk
LANG:fr
LANG:en
LANG:es
LANG:ja
LANG:no
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "international-contact");
        assert_eq!(
            contact.full_name,
            Some("François José María O'Connor-Smith".to_string())
        );
        assert_eq!(
            contact.organization,
            Some("Société Internationale Müller & Håkansson Inc.".to_string())
        );
        assert_eq!(
            contact.title,
            Some("Développeur Senior / シニア・デベロッパー".to_string())
        );

        // Email with international domain
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "françois@müller-company.com"));
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "jose.maria@håkansson.no"));

        // International phone numbers
        assert!(contact
            .phones
            .iter()
            .any(|value| value == "+33-1-42-86-83-02"));
        assert!(contact
            .phones
            .iter()
            .any(|value| value == "+47-22-12-34-56"));

        // Addresses with international characters
        assert_eq!(contact.addresses.len(), 2);

        // URL with international domain
        assert!(contact
            .urls
            .iter()
            .any(|value| value == "https://müller-håkansson.com"));

        // Categories with mixed languages
        assert!(!contact.categories.is_empty());

        // Note with multiple languages
        assert!(contact.note.as_ref().unwrap().contains("français"));
        assert!(contact.note.as_ref().unwrap().contains("日本語"));
    }

    #[test]
    fn test_fields_with_emoji_and_modern_unicode() {
        let vcard_data = r#"BEGIN:VCARD
VERSION:3.0
UID:emoji-contact
FN:Alex 🚀 Developer
ORG:Tech Startup 💻🌟
TITLE:Senior Dev 👨‍💻 & Team Lead 👑
EMAIL:alex@startup🚀.com
NOTE:Love coding 💻, coffee ☕, and travel 🌍. Currently working on AI 🤖 projects!
CATEGORIES:dev,startup,🚀,💻,AI
URL:https://github.com/alex-dev-🚀
END:VCARD"#;

        let contact = Contact::from_str(vcard_data).unwrap();

        assert_eq!(contact.uid, "emoji-contact");
        assert_eq!(contact.full_name, Some("Alex 🚀 Developer".to_string()));
        assert_eq!(contact.organization, Some("Tech Startup 💻🌟".to_string()));
        assert_eq!(
            contact.title,
            Some("Senior Dev 👨‍💻 & Team Lead 👑".to_string())
        );

        // Note that email with emoji domain might not be valid in practice,
        // but our parser should handle it gracefully
        assert!(contact
            .emails
            .iter()
            .any(|value| value == "alex@startup🚀.com"));

        // Note with emojis
        assert!(contact.note.as_ref().unwrap().contains("💻"));
        assert!(contact.note.as_ref().unwrap().contains("🤖"));

        // Categories with emojis
        assert!(!contact.categories.is_empty());

        // URL with emoji
        assert!(contact
            .urls
            .iter()
            .any(|value| value == "https://github.com/alex-dev-🚀"));
    }
}
