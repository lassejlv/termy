//! The Program Status Protocol, OSC 7501
//! (<https://www.superlogical.com/rex/docs/build/program-status>, revision 0.4): programs
//! report what they are doing as records the terminal keeps, one per id. Presentation is
//! the embedder's: it reads the records after [`Event::ProgramStatus`].

use super::Terminal;
use super::base64;
use super::event::Event;
use super::palette::Rgb;

/// Most records kept; past it the least recently updated one is removed.
const MAX_RECORDS: usize = 256;
/// Longest whole sequence, OSC through ST, so the payload after `7501;` is shorter.
const MAX_SEQUENCE: usize = 4096;
const MAX_KEY: usize = 16;
const MAX_MSG_ENCODED: usize = 2732;
pub(super) const MAX_MSG: usize = 2048;
const MAX_TITLE_ENCODED: usize = 256;
pub(super) const MAX_TITLE: usize = 192;
const MAX_APP: usize = 32;
const MAX_ID: usize = 128;
const MAX_SEGMENT: usize = 32;
const MAX_DEPTH: usize = 8;

/// What a program reports it is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusState {
    /// At rest, waiting for the user's next instruction.
    Idle,
    /// Running, perhaps with a progress percentage.
    Working,
    /// Finished; the user hasn't seen the result yet.
    Done,
    /// Can't continue until the user does something ([`BlockedKind`] says what).
    Blocked,
    /// Failed and stopped.
    Error,
}

/// What a blocked program waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockedKind {
    /// Approval to do something.
    Permission,
    /// The user must type an answer.
    Question,
    /// A login, token or credential.
    Auth,
}

/// One program status record: exactly the keys of the last report for its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRecord {
    id: String,
    state: StatusState,
    kind: Option<BlockedKind>,
    progress: Option<u8>,
    app: Option<String>,
    title: Option<String>,
    msg: Option<String>,
    indicator: Option<Rgb>,
    title_color: Option<Rgb>,
}

impl StatusRecord {
    /// The root record of an OSC 21337 session status: idle, with its colors.
    pub(super) fn session(
        title: Option<String>,
        msg: Option<String>,
        indicator: Option<Rgb>,
        title_color: Option<Rgb>,
    ) -> Self {
        StatusRecord {
            id: String::new(),
            state: StatusState::Idle,
            kind: None,
            progress: None,
            app: None,
            title,
            msg,
            indicator,
            title_color,
        }
    }

    /// `""` for the root record, else a `/`-separated path (`build/test` is a child of `build`).
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn state(&self) -> StatusState {
        self.state
    }

    /// For [`StatusState::Blocked`] only.
    pub fn kind(&self) -> Option<BlockedKind> {
        self.kind
    }

    /// 0-100 for working or blocked records; `None` means indeterminate.
    pub fn progress(&self) -> Option<u8> {
        self.progress
    }

    /// The record's own program identifier; [`ProgramStatus::app`] adds inheritance.
    pub fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// A short label (decoded from base64, no control characters).
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// One line on what the record is doing, waiting for or finished.
    pub fn msg(&self) -> Option<&str> {
        self.msg.as_deref()
    }

    /// The color of the tab's dot (OSC 21337 `indicator`; 7501 records have none).
    pub fn indicator(&self) -> Option<Rgb> {
        self.indicator
    }

    /// The title's color (OSC 21337 `status-color`).
    pub fn title_color(&self) -> Option<Rgb> {
        self.title_color
    }
}

/// The records of one terminal, least recently updated first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramStatus {
    records: Vec<StatusRecord>,
    /// The program sent OSC 7501: OSC 21337 is ignored from then on.
    native: bool,
    /// The root record is an OSC 21337 session status.
    session: bool,
}

crate::snapshot::record!(StatusRecord {
    id,
    state,
    kind,
    progress,
    app,
    title,
    msg,
    indicator,
    title_color
});

impl ProgramStatus {
    /// Every record, least recently updated first.
    pub fn records(&self) -> &[StatusRecord] {
        &self.records
    }

    pub fn get(&self, id: &str) -> Option<&StatusRecord> {
        self.records.iter().find(|r| r.id == id)
    }

    /// The record's program: its own `app`, else its nearest ancestor's.
    pub fn app<'a>(&'a self, record: &'a StatusRecord) -> Option<&'a str> {
        let mut id = record.id.as_str();
        loop {
            if let Some(app) = self.get(id).and_then(|r| r.app.as_deref()) {
                return Some(app);
            }
            if id.is_empty() {
                return None;
            }
            id = id.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub(super) fn is_native(&self) -> bool {
        self.native
    }

    /// Replaces the root record with an OSC 21337 status, or removes it (`None`).
    pub(super) fn set_session(&mut self, record: Option<StatusRecord>) {
        self.records.retain(|r| !r.id.is_empty());
        self.session = record.is_some();
        if let Some(record) = record {
            self.set(record);
        }
    }

    /// A 7501 report arrived: it takes over from OSC 21337.
    fn go_native(&mut self) {
        if !self.native {
            self.native = true;
            if self.session {
                self.set_session(None);
            }
        }
    }

    fn set(&mut self, record: StatusRecord) {
        self.records.retain(|r| r.id != record.id);
        if self.records.len() == MAX_RECORDS {
            self.records.remove(0);
        }
        self.records.push(record);
    }

    /// Removes `id` and every record beneath it; all records for the root.
    fn clear(&mut self, id: &str) {
        self.records.retain(|r| {
            !(id.is_empty()
                || r.id == id
                || r.id
                    .strip_prefix(id)
                    .is_some_and(|rest| rest.starts_with('/')))
        });
    }

    /// Drops working and blocked records: their program exited or a new prompt began.
    /// Returns whether any were dropped.
    fn drop_running(&mut self) -> bool {
        let before = self.records.len();
        self.records
            .retain(|r| !matches!(r.state, StatusState::Working | StatusState::Blocked));
        self.records.len() != before
    }
}

/// A parsed report, applied only when every pair passed.
enum Report {
    Set(StatusRecord),
    Clear(String),
}

impl Terminal {
    /// OSC 7501 ; pairs | ? — `rest` is the payload after `7501;`.
    pub(super) fn osc_program_status(&mut self, rest: &[u8], st: &str) {
        if rest == b"?" {
            self.reply(format_args!(
                "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth{st}"
            ));
            return;
        }
        // `ESC ] 7501 ;` and the terminator count toward the sequence limit.
        if rest.len() + 7 + st.len() > MAX_SEQUENCE {
            return;
        }
        let Some(report) = parse(rest) else {
            return;
        };
        self.status.go_native();
        match report {
            Report::Set(record) => self.status.set(record),
            Report::Clear(id) => self.status.clear(&id),
        }
        self.events.push(Event::ProgramStatus);
    }

    /// The records programs reported with OSC 7501.
    pub fn program_status(&self) -> &ProgramStatus {
        &self.status
    }

    /// Tells the terminal its program exited: working and blocked records are dropped, as
    /// at a new shell prompt (OSC 133;A). A [`crate::Session`] calls this itself.
    pub fn program_exited(&mut self) {
        self.flush_sync();
        self.drop_running_status();
    }

    pub(super) fn drop_running_status(&mut self) {
        if self.status.drop_running() {
            self.events.push(Event::ProgramStatus);
        }
    }
}

/// The report in `body`, or `None` when it must be ignored whole.
fn parse(body: &[u8]) -> Option<Report> {
    let mut state = None;
    let (mut id, mut kind, mut progress, mut app, mut title, mut msg) =
        (None, None, None, None, None, None);
    for pair in body.split(|&b| b == b':') {
        let Some(eq) = pair.iter().position(|&b| b == b'=') else {
            continue;
        };
        let (key, value) = (pair[..eq].trim_ascii(), pair[eq + 1..].trim_ascii());
        if key.is_empty() || !key.iter().all(u8::is_ascii_lowercase) {
            continue;
        }
        if key.len() > MAX_KEY {
            return None;
        }
        if !value
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
        {
            continue;
        }
        match key {
            b"state" => state = Some(value),
            b"id" => id = Some(value),
            b"kind" => kind = Some(value),
            b"progress" => progress = Some(value),
            b"app" => app = Some(value),
            b"title" => title = Some(value),
            b"msg" => msg = Some(value),
            _ => {}
        }
    }
    let state = match state? {
        b"idle" => Some(StatusState::Idle),
        b"working" => Some(StatusState::Working),
        b"done" => Some(StatusState::Done),
        b"blocked" => Some(StatusState::Blocked),
        b"error" => Some(StatusState::Error),
        b"clear" => None,
        _ => return None,
    };
    let id = match id {
        Some(id) => valid_id(id)?,
        None => String::new(),
    };
    let Some(state) = state else {
        return Some(Report::Clear(id));
    };
    let app = match app {
        Some(app) if app.len() > MAX_APP => return None,
        Some(app) if !app.is_empty() && app.iter().all(|&b| id_byte(b)) => {
            Some(String::from_utf8(app.to_vec()).ok()?)
        }
        _ => None,
    };
    let kind = match (state, kind) {
        (StatusState::Blocked, Some(b"permission")) => Some(BlockedKind::Permission),
        (StatusState::Blocked, Some(b"question")) => Some(BlockedKind::Question),
        (StatusState::Blocked, Some(b"auth")) => Some(BlockedKind::Auth),
        _ => None,
    };
    let progress = match state {
        StatusState::Working | StatusState::Blocked => progress
            .filter(|p| !p.is_empty() && p.len() <= 3 && p.iter().all(u8::is_ascii_digit))
            .and_then(|p| std::str::from_utf8(p).ok()?.parse::<u8>().ok())
            .filter(|&p| p <= 100),
        _ => None,
    };
    Some(Report::Set(StatusRecord {
        id,
        state,
        kind,
        progress,
        app,
        title: match title {
            Some(t) => Some(text(t, MAX_TITLE_ENCODED, MAX_TITLE)?),
            None => None,
        },
        msg: match msg {
            Some(m) => Some(text(m, MAX_MSG_ENCODED, MAX_MSG)?),
            None => None,
        },
        indicator: None,
        title_color: None,
    }))
}

fn id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.+-".contains(&b)
}

/// An id matching the grammar and limits, or `None` (the report is ignored).
fn valid_id(id: &[u8]) -> Option<String> {
    if id.len() > MAX_ID {
        return None;
    }
    let mut depth = 0;
    for segment in id.split(|&b| b == b'/') {
        depth += 1;
        if segment.is_empty()
            || segment.len() > MAX_SEGMENT
            || depth > MAX_DEPTH
            || !segment.iter().all(|&b| id_byte(b))
        {
            return None;
        }
    }
    String::from_utf8(id.to_vec()).ok()
}

/// Base64 UTF-8 text within the limits and free of control characters; `None` discards
/// the report.
fn text(encoded: &[u8], max_encoded: usize, max: usize) -> Option<String> {
    if encoded.len() > max_encoded {
        return None;
    }
    let text = String::from_utf8(base64::decode(encoded)?).ok()?;
    (text.len() <= max && !text.chars().any(char::is_control)).then_some(text)
}

crate::snapshot::record!(
    ProgramStatus {
        records,
        native,
        session
    },
    |v| v.records.len() <= MAX_RECORDS
        && v.records
            .iter()
            .all(|r| r.id.len() <= MAX_ID && r.progress.is_none_or(|p| p <= 100))
);
