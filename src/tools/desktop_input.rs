use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use ashpd::desktop::{
    remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions},
    Session,
};
use futures_util::StreamExt;
use rmcp::model::{JsonObject, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    sync::{oneshot, watch, Mutex},
    time::{sleep, sleep_until, timeout, timeout_at, Instant},
};

use crate::mcp::{output_schema, ToolParams, ToolProvider};

const SESSION_LENGTH: Duration = Duration::from_secs(60);
const CONSENT_TIMEOUT: Duration = Duration::from_secs(90);
const ACTION_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CHARACTERS: usize = 256;
static ACTIVE: Mutex<Option<InputSession>> = Mutex::const_new(None);
static STOP_INPUT: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::channel(()).0);

#[derive(Default)]
pub struct DesktopInput;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputParams {
    /// Ask for portal consent to control the selected devices for up to 60 seconds.
    Start {
        #[serde(default)]
        pointer: bool,
        #[serde(default)]
        keyboard: bool,
    },
    /// Report the active session and which devices were granted.
    Status,
    /// Release all input devices and end the session.
    Stop,
    /// Move by a relative offset in logical pixels.
    MouseMove {
        dx: i16,
        dy: i16,
    },
    MouseClick {
        button: Button,
    },
    MouseDoubleClick {
        button: Button,
    },
    MouseDown {
        button: Button,
    },
    MouseUp {
        button: Button,
    },
    /// Hold the button while moving by a relative offset in logical pixels.
    MouseDrag {
        button: Button,
        dx: i16,
        dy: i16,
    },
    /// Scroll in discrete steps. Positive values scroll right and down.
    MouseScroll {
        #[serde(default)]
        horizontal: i8,
        #[serde(default)]
        vertical: i8,
    },
    KeyPress {
        key: Key,
    },
    KeyCombo {
        #[schemars(length(min = 1, max = 4))]
        modifiers: Vec<Modifier>,
        key: Key,
    },
    /// Type printable text into the focused surface, up to 256 characters.
    TypeText {
        #[schemars(length(min = 1, max = MAX_CHARACTERS))]
        text: String,
    },
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    fn evdev_code(self) -> i32 {
        0x110 + self as i32
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Super,
}

impl Modifier {
    fn keysym(self) -> i32 {
        match self {
            Self::Ctrl => 0xffe3,
            Self::Alt => 0xffe9,
            Self::Shift => 0xffe1,
            Self::Super => 0xffeb,
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Key {
    /// A single character or a key name such as Return, Escape, Left or F1.
    Name(String),
    /// A numeric X11 keysym for keys outside the named set.
    Keysym(i32),
}

impl Key {
    fn keysym(&self) -> Result<i32> {
        match self {
            Self::Keysym(value) if (1..=0x1fff_ffff).contains(value) => Ok(*value),
            Self::Keysym(_) => bail!("Invalid X11 keysym"),
            Self::Name(name) => {
                if let Some(character) = name.chars().next().filter(|_| name.chars().count() == 1) {
                    ensure!(
                        !character.is_control(),
                        "Use a named key for control characters"
                    );
                    return Ok(character_keysym(character));
                }
                Ok(match name.as_str() {
                    "BackSpace" => 0xff08,
                    "Tab" => 0xff09,
                    "Return" | "Enter" => 0xff0d,
                    "Escape" => 0xff1b,
                    "Home" => 0xff50,
                    "Left" => 0xff51,
                    "Up" => 0xff52,
                    "Right" => 0xff53,
                    "Down" => 0xff54,
                    "Page_Up" => 0xff55,
                    "Page_Down" => 0xff56,
                    "End" => 0xff57,
                    "Insert" => 0xff63,
                    "Delete" => 0xffff,
                    "Space" | "space" => 0x20,
                    _ => {
                        let number = name.strip_prefix('F').and_then(|number| number.parse::<i32>().ok())
                            .filter(|number| (1..=35).contains(number))
                            .context("Unknown key name. Use a character, common key name or numeric X11 keysym")?;
                        0xffbd + number
                    }
                })
            }
        }
    }
}

fn character_keysym(character: char) -> i32 {
    match character {
        ' '..='~' | '\u{a0}'..='\u{ff}' => character as i32,
        _ => 0x0100_0000 | character as i32,
    }
}

impl ToolParams for InputParams {
    fn input_schema() -> Value {
        let mut schema =
            serde_json::to_value(schemars::schema_for!(Self)).expect("serializable tool schema");
        schema["type"] = json!("object");
        schema
    }

    fn extract_params(arguments: &Value) -> Result<Self> {
        let params: Self = serde_json::from_value(arguments.clone())?;
        match &params {
            Self::Start { pointer, keyboard } => {
                ensure!(*pointer || *keyboard, "Select at least one input device")
            }
            Self::KeyPress { key } => {
                key.keysym()?;
            }
            Self::KeyCombo { modifiers, key } => {
                let keysym = key.keysym()?;
                ensure!(
                    !modifiers.is_empty()
                        && modifiers.len() <= 4
                        && modifiers.iter().enumerate().all(|(index, modifier)| {
                            !modifiers[..index].contains(modifier) && modifier.keysym() != keysym
                        }),
                    "Pass one to four distinct modifiers and a different key"
                );
            }
            Self::TypeText { text } => ensure!(
                (1..=MAX_CHARACTERS).contains(&text.chars().count())
                    && !text.chars().any(char::is_control),
                "Pass 1 to {MAX_CHARACTERS} printable characters"
            ),
            _ => {}
        }
        Ok(params)
    }
}

#[derive(JsonSchema, Serialize)]
struct InputResult {
    active: bool,
    pointer: bool,
    keyboard: bool,
    #[schemars(range(max = 60))]
    expires_in_seconds: u64,
}

impl ToolProvider for DesktopInput {
    const NAME: &'static str = "desktop_input";
    const DESCRIPTION: &'static str = "Move the pointer, click, drag, scroll or type on the local desktop during a short, user-approved RemoteDesktop portal session. Start and select pointer and/or keyboard before sending input.";
    type Params = InputParams;

    fn output_schema() -> Option<Arc<JsonObject>> {
        Some(output_schema::<InputResult>())
    }

    fn annotations() -> Option<ToolAnnotations> {
        Some(ToolAnnotations::from_raw(
            None,
            Some(false),
            Some(true),
            Some(false),
            Some(true),
        ))
    }

    async fn execute_with_params(&self, params: Self::Params) -> Result<Value> {
        Self::execute_with_result(async || Ok(json!(run_action(params).await?))).await
    }
}

struct InputSession {
    portal: RemoteDesktop,
    session: Arc<Session<RemoteDesktop>>,
    devices: DeviceType,
    held_buttons: [bool; 3],
    deadline: Instant,
    _watcher: oneshot::Sender<()>,
}

fn status(active: &Option<InputSession>) -> InputResult {
    let devices = active
        .as_ref()
        .map_or(DeviceType::empty(), |session| session.devices);
    let remaining = active.as_ref().map_or(Duration::ZERO, |session| {
        session.deadline.saturating_duration_since(Instant::now())
    });
    InputResult {
        active: !remaining.is_zero(),
        pointer: devices.contains(DeviceType::POINTER),
        keyboard: devices.contains(DeviceType::KEYBOARD),
        expires_in_seconds: remaining.as_millis().div_ceil(1000) as u64,
    }
}

pub(crate) async fn end_session() {
    STOP_INPUT.send_replace(());
    if let Some(active) = ACTIVE.lock().await.take() {
        let _ = timeout(Duration::from_secs(2), active.session.close()).await;
    }
}

async fn run_action(params: InputParams) -> Result<InputResult> {
    if matches!(params, InputParams::Stop) {
        end_session().await;
        return Ok(status(&None));
    }
    let mut stopped = STOP_INPUT.subscribe();
    let mut active = ACTIVE.lock().await;
    if active
        .as_ref()
        .is_some_and(|session| session.deadline <= Instant::now())
    {
        active.take();
    }
    match params {
        InputParams::Start { pointer, keyboard } => {
            ensure!(
                active.is_none(),
                "A desktop input session is already active"
            );
            let mut requested = DeviceType::empty();
            requested.set(DeviceType::POINTER, pointer);
            requested.set(DeviceType::KEYBOARD, keyboard);
            let consent = timeout(CONSENT_TIMEOUT, async {
                let connection = zbus::Connection::session()
                    .await
                    .context("Connect to the RemoteDesktop portal")?;
                start_session(connection, requested).await
            });
            *active = Some(tokio::select! {
                biased;
                _ = stopped.changed() => bail!("Desktop input was stopped before consent"),
                result = consent => result.context("Timed out waiting for RemoteDesktop portal consent")??,
            });
        }
        InputParams::Status => {}
        event => {
            active
                .as_ref()
                .context("Start a consented desktop input session first")?
                .validate(&event)?;
            // The operation owns the connection while input is in flight. Cancellation
            // or failure drops it, so the compositor releases any held keys and buttons.
            let mut current = active.take().expect("validated active session");
            let deadline = current.deadline.min(Instant::now() + ACTION_TIMEOUT);
            let operation = timeout_at(deadline, current.send(event));
            tokio::select! {
                biased;
                _ = stopped.changed() => bail!("Desktop input was stopped"),
                result = operation => result.context("Desktop input timed out and the session ended")?,
            }
                .map_err(|error| {
                    anyhow::anyhow!("Desktop input failed and the session ended: {error}")
                })?;
            *active = Some(current);
        }
    }
    Ok(status(&active))
}

async fn start_session(
    connection: zbus::Connection,
    requested: DeviceType,
) -> Result<InputSession> {
    let portal = RemoteDesktop::with_connection(connection).await?;
    ensure!(
        portal.available_device_types().await?.contains(requested),
        "The RemoteDesktop portal does not support the requested devices"
    );
    let session = Arc::new(portal.create_session(Default::default()).await?);
    // No restore token, screen stream, or clipboard permission is requested.
    portal
        .select_devices(
            &session,
            SelectDevicesOptions::default().set_devices(requested),
        )
        .await?
        .response()?;
    let devices = portal
        .start(&session, None, Default::default())
        .await?
        .response()?
        .devices()
        & requested;
    ensure!(
        !devices.is_empty(),
        "The RemoteDesktop portal did not grant input access"
    );

    let (watcher, stopped) = oneshot::channel();
    let deadline = Instant::now() + SESSION_LENGTH;
    let watched = session.clone();
    tokio::spawn(async move {
        let closed = async {
            let mut signals = watched.receive_closed().await?;
            signals.next().await;
            Ok::<_, ashpd::Error>(())
        };
        tokio::select! {
            _ = stopped => return,
            _ = closed => {},
            () = sleep_until(deadline) => {},
        }
        drop(watched);
        let mut active = ACTIVE.lock().await;
        if active
            .as_ref()
            .is_some_and(|session| session.deadline == deadline)
        {
            active.take();
        }
    });
    Ok(InputSession {
        portal,
        session,
        devices,
        held_buttons: [false; 3],
        deadline,
        _watcher: watcher,
    })
}

impl InputSession {
    fn validate(&self, params: &InputParams) -> Result<()> {
        let device = match params {
            InputParams::KeyPress { .. }
            | InputParams::KeyCombo { .. }
            | InputParams::TypeText { .. } => DeviceType::KEYBOARD,
            _ => DeviceType::POINTER,
        };
        ensure!(
            self.devices.contains(device),
            "The portal did not grant access to that input device"
        );
        match *params {
            InputParams::MouseDown { button }
            | InputParams::MouseClick { button }
            | InputParams::MouseDoubleClick { button }
            | InputParams::MouseDrag { button, .. } => ensure!(
                !self.held_buttons[button as usize],
                "That pointer button is already held"
            ),
            InputParams::MouseUp { button } => ensure!(
                self.held_buttons[button as usize],
                "That pointer button is not held"
            ),
            _ => {}
        }
        Ok(())
    }

    async fn send(&mut self, params: InputParams) -> Result<()> {
        match params {
            InputParams::MouseMove { dx, dy } => self.motion(dx, dy).await?,
            InputParams::MouseClick { button } => self.click(button).await?,
            InputParams::MouseDoubleClick { button } => {
                self.click(button).await?;
                sleep(Duration::from_millis(60)).await;
                self.click(button).await?;
            }
            InputParams::MouseDown { button } => self.button(button, KeyState::Pressed).await?,
            InputParams::MouseUp { button } => self.button(button, KeyState::Released).await?,
            InputParams::MouseDrag { button, dx, dy } => {
                self.button(button, KeyState::Pressed).await?;
                self.motion(dx, dy).await?;
                sleep(Duration::from_millis(40)).await;
                self.button(button, KeyState::Released).await?;
            }
            InputParams::MouseScroll {
                horizontal,
                vertical,
            } => {
                for (axis, steps) in [(Axis::Horizontal, horizontal), (Axis::Vertical, vertical)] {
                    if steps != 0 {
                        self.portal
                            .notify_pointer_axis_discrete(
                                &self.session,
                                axis,
                                steps.into(),
                                Default::default(),
                            )
                            .await?;
                    }
                }
            }
            InputParams::KeyPress { key } => self.tap(key.keysym()?).await?,
            InputParams::KeyCombo { modifiers, key } => {
                let key = key.keysym()?;
                for modifier in &modifiers {
                    self.key(modifier.keysym(), KeyState::Pressed).await?;
                }
                self.tap(key).await?;
                for modifier in modifiers.iter().rev() {
                    self.key(modifier.keysym(), KeyState::Released).await?;
                }
            }
            InputParams::TypeText { text } => {
                for character in text.chars() {
                    self.tap(character_keysym(character)).await?;
                }
            }
            InputParams::Start { .. } | InputParams::Status | InputParams::Stop => unreachable!(),
        }
        Ok(())
    }

    async fn motion(&self, dx: i16, dy: i16) -> Result<()> {
        self.portal
            .notify_pointer_motion(&self.session, dx.into(), dy.into(), Default::default())
            .await?;
        Ok(())
    }

    async fn button(&mut self, button: Button, state: KeyState) -> Result<()> {
        self.portal
            .notify_pointer_button(
                &self.session,
                button.evdev_code(),
                state,
                Default::default(),
            )
            .await?;
        self.held_buttons[button as usize] = state == KeyState::Pressed;
        Ok(())
    }

    async fn click(&mut self, button: Button) -> Result<()> {
        self.button(button, KeyState::Pressed).await?;
        self.button(button, KeyState::Released).await
    }

    async fn key(&self, keysym: i32, state: KeyState) -> Result<()> {
        self.portal
            .notify_keyboard_keysym(&self.session, keysym, state, Default::default())
            .await?;
        Ok(())
    }

    async fn tap(&self, keysym: i32) -> Result<()> {
        self.key(keysym, KeyState::Pressed).await?;
        self.key(keysym, KeyState::Released).await
    }
}
