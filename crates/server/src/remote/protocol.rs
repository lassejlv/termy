#[cfg(target_os = "linux")]
use std::path::Path;

use crate::command::{Op, Request};
use crate::output::{Failure, Result};
use crate::wire;

const STATUS: u8 = 0;
const METHODS: &[(u8, &[&str])] = &[
    (STATUS, &["status"]),
    (1, &["ls"]),
    (2, &["whoami"]),
    (3, &["session", "list"]),
    (4, &["session", "new"]),
    (5, &["session", "rename"]),
    (6, &["session", "switch"]),
    (7, &["session", "close"]),
    (8, &["tab", "list"]),
    (9, &["tab", "new"]),
    (10, &["tab", "rename"]),
    (11, &["tab", "switch"]),
    (12, &["tab", "close"]),
    (13, &["pane", "list"]),
    (14, &["pane", "close"]),
    (15, &["split"]),
    (16, &["focus"]),
    (17, &["resize"]),
    (18, &["run"]),
    (19, &["send"]),
    (20, &["key"]),
    (21, &["capture"]),
    (22, &["wait"]),
    (23, &["new"]),
    (24, &["list"]),
    (25, &["close"]),
    (26, &["session", "ls"]),
    (27, &["tab", "ls"]),
    (28, &["pane", "ls"]),
    (29, &["pane", "split"]),
    (30, &["pane", "focus"]),
    (31, &["pane", "resize"]),
    (32, &["pane", "send"]),
    (33, &["pane", "key"]),
    (34, &["pane", "send-key"]),
    (35, &["pane", "capture"]),
    (36, &["pane", "wait"]),
    (37, &["send-key"]),
];

pub(super) fn status() -> [u8; 5] {
    [STATUS, 0, 0, 0, 0]
}

fn validate(request: Request) -> Result<Request> {
    match request.op {
        Op::Start | Op::Shutdown => return Err(Failure::invalid("server lifecycle is local only")),
        Op::Status
        | Op::List(_)
        | Op::Whoami
        | Op::Create(..)
        | Op::Switch(..)
        | Op::Rename(..)
        | Op::Close(_)
        | Op::Resize(..)
        | Op::Send { .. }
        | Op::Key(_)
        | Op::Capture(_)
        | Op::Wait(..) => {}
    }
    Ok(request)
}

pub(super) fn encode(args: &[String]) -> Result<(Request, Vec<u8>)> {
    let (request, words) = Request::remote(args).map_err(Failure::invalid)?;
    let request = validate(request)?;
    let &(code, method) = METHODS
        .iter()
        .find(|(_, m)| words.get(..m.len()).is_some_and(|a| a == *m))
        .ok_or_else(|| Failure::invalid("use termy ctl --server NAME COMMAND [OPTIONS]"))?;
    let mut message = vec![code];
    wire::args(&mut message, &words[method.len()..]);
    Ok((request, message))
}

#[cfg(target_os = "linux")]
pub(super) fn decode<'a>(bytes: &'a [u8], home: &Path) -> Result<(Request, &'a [u8])> {
    let mut reader = wire::Reader(bytes);
    let code = reader.byte()?;
    let (_, method) = METHODS
        .iter()
        .find(|(id, _)| *id == code)
        .ok_or_else(|| Failure::invalid("unknown remote operation"))?;
    let mut args: Vec<_> = method.iter().map(ToString::to_string).collect();
    args.extend(reader.args()?);
    if args.len() > 4096 || args.iter().any(|arg| arg.contains('\0')) {
        return Err(Failure::invalid("invalid remote parameters"));
    }
    let req = validate(Request::parse(&args, home, None).map_err(Failure::invalid)?)?;
    if reader.0.len() > crate::command::INPUT_LIMIT
        || !reader.0.is_empty() && !matches!(req.op, Op::Send { text: None, .. })
    {
        return Err(Failure::invalid("invalid remote input"));
    }
    Ok((req, reader.0))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::command::Kind;

    fn encode_words(words: &[&str]) -> Result<Vec<u8>> {
        let args: Vec<_> = words.iter().map(ToString::to_string).collect();
        encode(&args).map(|(_, bytes)| bytes)
    }

    #[test]
    fn no_caller_pane_search_path_or_local_directory_crosses_the_wire() {
        let home = Path::new("/on-the-host");
        for (args, path) in [
            (&["session", "new", "--", "sh"][..], Some(home.to_owned())),
            (&["tab", "new", "--", "sh"], None),
            (
                &["split", "right", "--cwd", "work", "--", "sh"],
                Some(home.join("work")),
            ),
            (
                &["run", "-p", "p17", "--cwd", "/tmp", "--", "sh"],
                Some("/tmp".into()),
            ),
        ] {
            let bytes = encode_words(args).unwrap();
            let (req, input) = decode(&bytes, home).unwrap();
            assert!(input.is_empty() && req.source.is_none());
            let Op::Create(_, open) = req.op else {
                panic!("creation expected")
            };
            assert_eq!(open.cwd, path);
            assert_eq!(open.command, ["sh"]);
            assert!(open.search_path.is_none() && open.grid.is_none());
        }
        let mut bytes = encode_words(&["send", "--stdin", "--json", "-p", "p17"]).unwrap();
        bytes.extend([0, 0xff, b'\n']);
        let (req, input) = decode(&bytes, home).unwrap();
        assert!(req.json);
        let target = req.target.unwrap();
        assert_eq!((target.kind, target.id), (Kind::Pane, 17));
        assert_eq!(input, [0, 0xff, b'\n']);
    }

    #[test]
    fn flags_can_precede_or_split_the_verb_without_modifying_literal_arguments() {
        let home = Path::new("/home/test");
        let args = encode_words(&["session", "--json", "list"]).unwrap();
        let (req, _) = decode(&args, home).unwrap();
        assert!(req.json && matches!(req.op, Op::List(Some(Kind::Session))));
        let args = encode_words(&["-p", "p17", "pane", "--enter", "send", "--", "--json"]).unwrap();
        let (req, _) = decode(&args, home).unwrap();
        assert!(!req.json);
        assert_eq!(req.target.unwrap().id, 17);
        assert!(matches!(req.op, Op::Send { text: Some(value), enter: true } if value == "--json"));
    }

    #[test]
    fn lifecycle_trailing_data_and_malformed_frames_are_not_commands() {
        for args in [
            &["shutdown"][..],
            &["start"],
            &["logs"],
            &["server", "stop", "--yes"],
            &["remote", "add", "other"],
            &["--termy-server"],
            &["--server", "other", "ls"],
        ] {
            assert!(encode_words(args).is_err(), "{args:?}");
        }
        assert_eq!(encode_words(&["status"]).unwrap(), status());
        let home = Path::new("/home/test");
        for bytes in [
            &[][..],
            &[0xff, 0, 0, 0, 0],
            &[0, 0, 0],
            &[0, 0, 0, 0, 0, 0],
            &[0, 0xff, 0xff, 0xff, 0xff],
            &[0, 1, 0, 0, 0, 1, 0, 0, 0, 0xff],
            wire::MAGIC,
        ] {
            assert!(decode(bytes, home).is_err(), "{bytes:?}");
        }
        let mut status_with_shutdown = vec![0];
        wire::args(&mut status_with_shutdown, &["shutdown".into()]);
        assert!(decode(&status_with_shutdown, home).is_err());
        let mut raw = encode_words(&["send", "--stdin"]).unwrap();
        raw.extend(vec![0; crate::command::INPUT_LIMIT + 1]);
        assert!(decode(&raw, home).is_err());
        let command = encode_words(&["run", "--", "bad\0name"]).unwrap();
        assert!(decode(&command, home).is_err());
    }
}
