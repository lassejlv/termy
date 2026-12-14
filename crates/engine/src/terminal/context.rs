//! UAPI.15 OSC 3008 hierarchical context signalling, as systemd's run0, systemd-nspawn and
//! systemd-vmspawn send it: `OSC 3008 ; start=id ; field=value ... ST` opens a context (or
//! updates it, ending its subcontexts), `OSC 3008 ; end=id ... ST` closes it and its
//! subcontexts. The innermost context is the active one: an embedder may tint the output
//! under `elevate`, show a breadcrumb of hosts and containers, and so on.

use super::Terminal;
use super::event::Event;

/// Contexts kept; later ones are dropped, as the spec asks.
const MAX_CONTEXTS: usize = 32;
const MAX_ID: usize = 64;
const MAX_FIELD: usize = 1024;

/// What opened a context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContextKind {
    /// No `type=` given, or one this spec version doesn't define.
    #[default]
    Unknown,
    Boot,
    Container,
    Vm,
    /// Higher privileges (run0 to root).
    Elevate,
    /// Other privileges (run0 to another user).
    Chpriv,
    /// The same privileges (run0 to oneself).
    Subcontext,
    Remote,
    Shell,
    Command,
    App,
    Service,
    Session,
}

checkpoint_enum!(ContextKind { 0 => Unknown, 1 => Boot, 2 => Container, 3 => Vm, 4 => Elevate, 5 => Chpriv, 6 => Subcontext, 7 => Remote, 8 => Shell, 9 => Command, 10 => App, 11 => Service, 12 => Session });

impl ContextKind {
    fn parse(name: &str) -> ContextKind {
        match name {
            "boot" => ContextKind::Boot,
            "container" => ContextKind::Container,
            "vm" => ContextKind::Vm,
            "elevate" => ContextKind::Elevate,
            "chpriv" => ContextKind::Chpriv,
            "subcontext" => ContextKind::Subcontext,
            "remote" => ContextKind::Remote,
            "shell" => ContextKind::Shell,
            "command" => ContextKind::Command,
            "app" => ContextKind::App,
            "service" => ContextKind::Service,
            "session" => ContextKind::Session,
            _ => ContextKind::Unknown,
        }
    }
}

/// One OSC 3008 context; empty strings for fields its start sequence didn't give.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub id: String,
    pub kind: ContextKind,
    pub user: String,
    pub hostname: String,
    pub cwd: String,
    pub cmdline: String,
    pub target_user: String,
    pub target_host: String,
    /// The VM's or container's name.
    pub name: String,
}

checkpoint!(Context {
    id,
    kind,
    user,
    hostname,
    cwd,
    cmdline,
    target_user,
    target_host,
    name
});

/// `\x3b` and `\x5c` back to `;` and `\`; `None` past `max` bytes or not UTF-8. (The parser
/// already dropped control characters.)
fn unescape(value: &[u8], max: usize) -> Option<String> {
    if value.len() > 4 * max {
        return None;
    }
    let text = std::str::from_utf8(value).ok()?;
    let text = text.replace("\\x3b", ";").replace("\\x5c", "\\");
    (text.len() <= max).then_some(text)
}

impl Terminal {
    pub(super) fn osc_context(&mut self, rest: &[u8]) {
        let mut fields = rest.split(|&b| b == b';');
        let Some((verb, id)) = fields.next().and_then(|f| {
            let eq = f.iter().position(|&b| b == b'=')?;
            Some((&f[..eq], &f[eq + 1..]))
        }) else {
            return;
        };
        let Some(id) = unescape(id, MAX_ID) else {
            return;
        };
        if id.is_empty() || !id.bytes().all(|b| (0x20..0x7f).contains(&b)) {
            return;
        }
        let found = self.contexts.iter().position(|c| c.id == id);
        match (verb, found) {
            (b"start", found) => {
                if found.is_none() && self.contexts.len() >= MAX_CONTEXTS {
                    return;
                }
                let mut context = Context {
                    id,
                    ..Context::default()
                };
                for field in fields {
                    let Some(eq) = field.iter().position(|&b| b == b'=') else {
                        continue;
                    };
                    let slot = match &field[..eq] {
                        b"type" => {
                            if let Ok(kind) = std::str::from_utf8(&field[eq + 1..]) {
                                context.kind = ContextKind::parse(kind);
                            }
                            continue;
                        }
                        b"user" => &mut context.user,
                        b"hostname" => &mut context.hostname,
                        b"cwd" => &mut context.cwd,
                        b"cmdline" => &mut context.cmdline,
                        b"targetuser" => &mut context.target_user,
                        b"targethost" => &mut context.target_host,
                        b"vm" | b"container" => &mut context.name,
                        _ => continue,
                    };
                    if let Some(value) = unescape(&field[eq + 1..], MAX_FIELD) {
                        *slot = value;
                    }
                }
                if let Some(i) = found {
                    self.contexts.truncate(i);
                }
                self.contexts.push(context);
            }
            (b"end", Some(i)) => self.contexts.truncate(i),
            _ => return,
        }
        self.events.push(Event::Contexts);
    }

    /// The open OSC 3008 contexts, outermost first; the last one is active.
    pub fn contexts(&self) -> &[Context] {
        &self.contexts
    }
}
