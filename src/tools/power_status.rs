use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::time::timeout;
use zbus::{fdo, Connection, OwnedObjectPath, OwnedVariant};

use crate::mcp::{
    local_setting_annotations, output_schema, read_only_annotations, ToolParams, ToolProvider,
};

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const PROFILES: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
const LEGACY_PROFILES: &str = "net.hadess.PowerProfiles";
const LEGACY_PROFILES_PATH: &str = "/net/hadess/PowerProfiles";
const READ_TIMEOUT: Duration = Duration::from_secs(5);

type Properties = HashMap<String, OwnedVariant>;

const PROFILE_ENDPOINTS: [(&str, &str); 2] = [
    (PROFILES, PROFILES_PATH),
    (LEGACY_PROFILES, LEGACY_PROFILES_PATH),
];

#[derive(Default)]
pub struct PowerStatus;

#[derive(Default)]
pub struct SetPowerProfile;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPowerProfileParams {
    profile: Profile,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Profile {
    PowerSaver,
    Balanced,
    Performance,
}

impl Profile {
    fn as_str(&self) -> &'static str {
        match self {
            Self::PowerSaver => "power-saver",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
        }
    }
}

impl ToolParams for SetPowerProfileParams {
    fn input_schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["profile"],
            "properties": {
                "profile": {"type": "string", "enum": ["power-saver", "balanced", "performance"]}
            }
        })
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        Ok(serde_json::from_value(arguments.clone())?)
    }
}

impl ToolProvider for SetPowerProfile {
    type Params = SetPowerProfileParams;

    const NAME: &'static str = "set_power_profile";
    const DESCRIPTION: &'static str =
        "Set and verify the desktop power profile. Use get_power_status to see available profiles.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<SetPowerProfileResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(local_setting_annotations())
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            timeout(READ_TIMEOUT, async {
                let connection = Connection::system()
                    .await
                    .context("Connect to the system D-Bus")?;
                set_profile(&connection, params.profile.as_str()).await
            })
            .await
            .context("Timed out checking or setting the power profile")?
        })
        .await
    }
}

pub struct PowerStatusParams;

impl ToolParams for PowerStatusParams {
    fn input_schema() -> Value {
        json!({"type": "object", "properties": {}, "additionalProperties": false})
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        anyhow::ensure!(
            arguments
                .as_object()
                .is_some_and(|fields| fields.is_empty()),
            "Power status takes no arguments"
        );
        Ok(Self)
    }
}

impl ToolProvider for PowerStatus {
    type Params = PowerStatusParams;

    const NAME: &'static str = "get_power_status";
    const DESCRIPTION: &'static str = "Read battery charge, charging state, time estimates and available power profiles. Reports the desktop's combined battery or UPS status.";

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<PowerStatusResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(read_only_annotations(false))
    }

    async fn execute_with_params(&self, _params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || {
            let connection = timeout(READ_TIMEOUT, Connection::system())
                .await
                .context("Timed out connecting to the system D-Bus")?
                .context("Connect to the system D-Bus")?;
            Ok(serde_json::to_value(read_status(&connection).await?)?)
        })
        .await
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Battery {
    kind: &'static str,
    #[schemars(range(min = 0, max = 100))]
    percentage: f64,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_to_empty_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_to_full_seconds: Option<i64>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PowerProfiles {
    active: String,
    available: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PowerStatusResult {
    on_battery: bool,
    battery: Option<Battery>,
    power_profiles: Option<PowerProfiles>,
    #[serde(skip_serializing_if = "Option::is_none")]
    power_profiles_error: Option<String>,
}

async fn read_status(connection: &Connection) -> Result<PowerStatusResult> {
    let (battery, profiles) = tokio::join!(
        timeout(READ_TIMEOUT, read_battery(connection)),
        timeout(READ_TIMEOUT, read_power_profiles(connection)),
    );
    let (on_battery, battery) = battery.context("Timed out reading UPower")??;
    let mut status = PowerStatusResult {
        on_battery,
        battery,
        power_profiles: None,
        power_profiles_error: None,
    };
    match profiles {
        Ok(Ok(Some((_, profiles)))) => status.power_profiles = Some(profiles),
        Ok(Ok(None)) => {}
        Ok(Err(error)) => status.power_profiles_error = Some(format!("{error:#}")),
        Err(_) => status.power_profiles_error = Some("Timed out reading power profiles".into()),
    }
    Ok(status)
}

async fn read_battery(connection: &Connection) -> Result<(bool, Option<Battery>)> {
    let upower = zbus::Proxy::new(connection, UPOWER, UPOWER_PATH, UPOWER)
        .await
        .context("Open UPower proxy")?;
    let on_battery: bool = upower
        .get_property("OnBattery")
        .await
        .context("Read UPower OnBattery")?;
    let display: OwnedObjectPath = upower
        .call("GetDisplayDevice", &())
        .await
        .context("Get the UPower display device")?;
    let properties = get_properties(
        connection,
        UPOWER,
        display.as_str(),
        "org.freedesktop.UPower.Device",
    )
    .await
    .context("Read the UPower display device")?;
    if !property::<bool>(&properties, "IsPresent")? {
        return Ok((on_battery, None));
    }

    let kind = match property::<u32>(&properties, "Type")? {
        2 => "battery",
        3 => "ups",
        _ => "unknown",
    };
    let percentage: f64 = property(&properties, "Percentage")?;
    anyhow::ensure!(
        (0.0..=100.0).contains(&percentage),
        "UPower returned a battery percentage outside 0–100"
    );
    let state = match property::<u32>(&properties, "State")? {
        1 => "charging",
        2 => "discharging",
        3 => "empty",
        4 => "fully_charged",
        5 => "pending_charge",
        6 => "pending_discharge",
        _ => "unknown",
    };
    let battery = Battery {
        kind,
        percentage,
        state,
        time_to_empty_seconds: time_estimate(&properties, "TimeToEmpty")?,
        time_to_full_seconds: time_estimate(&properties, "TimeToFull")?,
    };
    Ok((on_battery, Some(battery)))
}

type ProfileEndpoint = (&'static str, &'static str);

async fn read_power_profiles(
    connection: &Connection,
) -> Result<Option<(ProfileEndpoint, PowerProfiles)>> {
    for (service, path) in PROFILE_ENDPOINTS {
        match get_properties(connection, service, path, service).await {
            Ok(properties) => return Ok(Some(((service, path), parse_profiles(properties)?))),
            Err(error) if profiles_unavailable(&error) => continue,
            Err(error) => return Err(error).context("Read power profiles"),
        }
    }
    Ok(None)
}

fn parse_profiles(mut properties: Properties) -> Result<PowerProfiles> {
    let active = property::<&str>(&properties, "ActiveProfile")?.to_owned();
    let profiles = properties
        .remove("Profiles")
        .context("Missing Profiles property")?;
    let profiles = Vec::<Properties>::try_from(profiles).context("Invalid Profiles property")?;
    let available = profiles
        .iter()
        .map(|profile| Ok(property::<&str>(profile, "Profile")?.to_owned()))
        .collect::<Result<_>>()?;

    Ok(PowerProfiles { active, available })
}

#[derive(JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
struct SetPowerProfileResult {
    active: String,
    previous: String,
    changed: bool,
}

async fn set_profile(connection: &Connection, requested: &str) -> Result<Value> {
    let ((service, path), profiles) = read_power_profiles(connection)
        .await?
        .context("Power profile service is unavailable")?;
    anyhow::ensure!(
        profiles
            .available
            .iter()
            .any(|profile| profile == requested),
        "Power profile {requested} is unavailable. Available profiles: {}",
        profiles.available.join(", ")
    );
    let changed = profiles.active != requested;
    if changed {
        connection
            .call_method(
                Some(service),
                path,
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &(
                    service,
                    "ActiveProfile",
                    zbus::wire::Variant::from(requested),
                ),
            )
            .await
            .map_err(|error| anyhow::anyhow!("Could not set the active power profile: {error}"))?;
        let properties = get_properties(connection, service, path, service)
            .await
            .context("Verify the active power profile")?;
        let active = property::<&str>(&properties, "ActiveProfile")?;
        anyhow::ensure!(
            active == requested,
            "Power profile {requested} was requested, but the active profile is {active}"
        );
    }
    Ok(json!(SetPowerProfileResult {
        active: requested.to_owned(),
        previous: profiles.active,
        changed,
    }))
}

async fn get_properties(
    connection: &Connection,
    service: &str,
    path: &str,
    interface: &str,
) -> zbus::Result<Properties> {
    let reply = connection
        .call_method(
            Some(service),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(interface,),
        )
        .await?;
    reply.body().deserialize()
}

fn profiles_unavailable(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::FDO(error) if matches!(
        error.as_ref(),
        fdo::Error::ServiceUnknown(_) | fdo::Error::NameHasNoOwner(_)
            | fdo::Error::UnknownObject(_) | fdo::Error::UnknownInterface(_)
    ))
}

fn property<'a, T>(properties: &'a Properties, name: &str) -> Result<T>
where
    T: TryFrom<&'a OwnedVariant>,
    T::Error: std::error::Error + Send + Sync + 'static,
{
    let value = properties
        .get(name)
        .with_context(|| format!("Missing {name} property"))?;
    T::try_from(value).with_context(|| format!("Invalid {name} property"))
}

fn time_estimate(properties: &Properties, name: &str) -> Result<Option<i64>> {
    properties
        .get(name)
        .map(|value| i64::try_from(value).with_context(|| format!("Invalid {name} property")))
        .transpose()
        .map(|seconds| seconds.filter(|&seconds| seconds > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY_PATH: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

    struct UPowerFixture {
        on_battery: bool,
        deny_display: bool,
    }

    #[zbus::interface(name = "org.freedesktop.UPower")]
    impl UPowerFixture {
        #[zbus(property)]
        fn on_battery(&self) -> bool {
            self.on_battery
        }

        fn get_display_device(&self) -> fdo::Result<OwnedObjectPath> {
            if self.deny_display {
                return Err(fdo::Error::AccessDenied("Display query denied".into()));
            }
            Ok(DISPLAY_PATH.try_into().unwrap())
        }
    }

    struct DisplayFixture {
        present: bool,
    }

    #[zbus::interface(name = "org.freedesktop.UPower.Device")]
    impl DisplayFixture {
        #[zbus(property)]
        fn is_present(&self) -> bool {
            self.present
        }

        #[zbus(property, name = "Type")]
        fn kind(&self) -> u32 {
            2
        }

        #[zbus(property)]
        fn percentage(&self) -> f64 {
            67.5
        }

        #[zbus(property)]
        fn state(&self) -> u32 {
            2
        }

        #[zbus(property)]
        fn time_to_empty(&self) -> i64 {
            3600
        }

        #[zbus(property)]
        fn time_to_full(&self) -> i64 {
            0
        }

        #[zbus(property)]
        fn serial(&self) -> &'static str {
            "private-fixture-serial"
        }
    }

    #[derive(Default)]
    struct ProfilesFixture {
        invalid_profile: bool,
        deny_write: bool,
        active: Option<String>,
    }

    #[zbus::interface(name = "org.freedesktop.UPower.PowerProfiles")]
    impl ProfilesFixture {
        #[zbus(property)]
        fn active_profile(&self) -> &str {
            self.active.as_deref().unwrap_or("balanced")
        }

        #[zbus(property)]
        fn set_active_profile(&mut self, profile: String) -> fdo::Result<()> {
            if self.deny_write {
                return Err(fdo::Error::AccessDenied("Profile change denied".into()));
            }
            self.active = Some(profile);
            Ok(())
        }

        #[zbus(property)]
        fn profiles(&self) -> Vec<Properties> {
            if self.invalid_profile {
                return vec![Properties::new()];
            }
            ["power-saver", "balanced", "performance"]
                .into_iter()
                .map(|name| {
                    Properties::from([
                        ("Profile".into(), zbus::wire::Str::from(name).into()),
                        (
                            "Driver".into(),
                            zbus::wire::Str::from("fixture-driver").into(),
                        ),
                    ])
                })
                .collect()
        }
    }

    struct LegacyProfilesFixture;

    #[zbus::interface(name = "net.hadess.PowerProfiles")]
    impl LegacyProfilesFixture {
        #[zbus(property)]
        fn active_profile(&self) -> &'static str {
            "power-saver"
        }

        #[zbus(property)]
        fn profiles(&self) -> Vec<Properties> {
            vec![Properties::from([(
                "Profile".into(),
                zbus::wire::Str::from("power-saver").into(),
            )])]
        }
    }

    async fn fixture(on_battery: bool, present: bool) -> (Connection, Connection) {
        let (server, client) = crate::test_support::peer_pair(
            UPowerFixture {
                on_battery,
                deny_display: false,
            },
            UPOWER_PATH,
        )
        .await;
        server
            .object_server()
            .at(DISPLAY_PATH, DisplayFixture { present })
            .await
            .unwrap();
        (server, client)
    }

    async fn query(client: &Connection) -> Result<Value> {
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), read_status(client))
            .await
            .expect("Power status fixture timed out")?;
        Ok(serde_json::to_value(status)?)
    }

    #[tokio::test]
    async fn reads_composite_battery_and_power_profiles() {
        let (server, client) = fixture(true, true).await;
        server
            .object_server()
            .at(PROFILES_PATH, ProfilesFixture::default())
            .await
            .unwrap();

        assert_eq!(
            query(&client).await.unwrap(),
            json!({
                "on_battery": true,
                "battery": {
                    "kind": "battery",
                    "percentage": 67.5,
                    "state": "discharging",
                    "time_to_empty_seconds": 3600
                },
                "power_profiles": {
                    "active": "balanced",
                    "available": ["power-saver", "balanced", "performance"]
                }
            })
        );
    }

    #[tokio::test]
    async fn reports_no_battery_and_no_profile_service() {
        let (_server, client) = fixture(false, false).await;
        assert_eq!(
            query(&client).await.unwrap(),
            json!({"on_battery": false, "battery": null, "power_profiles": null})
        );
    }

    #[tokio::test]
    async fn reads_the_legacy_profile_service_when_the_current_one_is_missing() {
        let (server, client) = fixture(false, false).await;
        server
            .object_server()
            .at(LEGACY_PROFILES_PATH, LegacyProfilesFixture)
            .await
            .unwrap();
        assert_eq!(
            query(&client).await.unwrap()["power_profiles"],
            json!({"active": "power-saver", "available": ["power-saver"]})
        );
    }

    #[tokio::test]
    async fn preserves_battery_data_when_profile_data_is_invalid() {
        let (server, client) = fixture(true, true).await;
        server
            .object_server()
            .at(
                PROFILES_PATH,
                ProfilesFixture {
                    invalid_profile: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let result = query(&client).await.unwrap();
        assert_eq!(result["battery"]["percentage"], 67.5);
        assert!(result["power_profiles"].is_null());
        assert_eq!(result["power_profiles_error"], "Missing Profile property");
    }

    #[tokio::test]
    async fn reports_a_denied_display_query_as_an_error() {
        let (_server, client) = crate::test_support::peer_pair(
            UPowerFixture {
                on_battery: true,
                deny_display: true,
            },
            UPOWER_PATH,
        )
        .await;
        let error = query(&client).await.unwrap_err();
        assert!(format!("{error:#}").contains("AccessDenied"));
    }

    #[tokio::test]
    async fn sets_and_verifies_an_available_profile() {
        let (_server, client) =
            crate::test_support::peer_pair(ProfilesFixture::default(), PROFILES_PATH).await;
        assert_eq!(
            set_profile(&client, "performance").await.unwrap(),
            json!({"active": "performance", "previous": "balanced", "changed": true}),
        );
        assert_eq!(
            set_profile(&client, "performance").await.unwrap(),
            json!({"active": "performance", "previous": "performance", "changed": false}),
        );
    }

    #[tokio::test]
    async fn reports_denied_and_unavailable_profiles() {
        let (server, client) = crate::test_support::peer_pair(
            ProfilesFixture {
                deny_write: true,
                ..Default::default()
            },
            PROFILES_PATH,
        )
        .await;
        server
            .object_server()
            .at(LEGACY_PROFILES_PATH, LegacyProfilesFixture)
            .await
            .unwrap();
        let denied = set_profile(&client, "power-saver").await.unwrap_err();
        assert!(format!("{denied:#}").contains("AccessDenied"));
        assert!(!set_profile(&client, "balanced").await.unwrap()["changed"]
            .as_bool()
            .unwrap());

        let (_server, client) =
            crate::test_support::peer_pair(LegacyProfilesFixture, LEGACY_PROFILES_PATH).await;
        assert!(set_profile(&client, "performance")
            .await
            .unwrap_err()
            .to_string()
            .contains("unavailable"));

        let (_server, client) = fixture(false, false).await;
        assert_eq!(
            set_profile(&client, "balanced")
                .await
                .unwrap_err()
                .to_string(),
            "Power profile service is unavailable",
        );
    }
}
