use std::path::Path;

use crate::command::{Op, Request};
use crate::output::{Failure, Result};
use crate::wire;

const METHODS: &[&[&str]] = &[
    &["status"],
    &["ls"],
    &["whoami"],
    &["session", "list"],
    &["session", "new"],
    &["session", "rename"],
    &["session", "switch"],
    &["session", "close"],
    &["tab", "list"],
    &["tab", "new"],
    &["tab", "rename"],
    &["tab", "switch"],
    &["tab", "close"],
    &["pane", "list"],
    &["pane", "close"],
    &["split"],
    &["focus"],
    &["resize"],
    &["run"],
    &["send"],
    &["key"],
    &["capture"],
    &["wait"],
    &["new"],
    &["list"],
    &["close"],
];

pub(super) fn status() -> [u8; 5] {
    [0; 5]
}

fn parse(args: &[String], home: &Path) -> Result<Request> {
    let request = Request::parse(args, home, None).map_err(Failure::invalid)?;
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
    let request = parse(args, Path::new(""))?;
    let mut words = args.to_vec();
    let command = if words.first().is_some_and(|s| s == "--json") {
        &words[1..]
    } else {
        &words[..]
    };
    let (code, method) = METHODS
        .iter()
        .enumerate()
        .find(|(_, m)| command.get(..m.len()).is_some_and(|a| a == **m))
        .ok_or_else(|| Failure::invalid("use termy ctl --server NAME COMMAND [OPTIONS]"))?;
    let offset = words.len() - command.len();
    words.drain(offset..offset + method.len());
    let mut message = vec![code as u8];
    wire::args(&mut message, &words);
    Ok((request, message))
}

#[cfg(target_os = "linux")]
pub(super) fn decode<'a>(bytes: &'a [u8], home: &Path) -> Result<(Request, &'a [u8])> {
    let mut reader = wire::Reader(bytes);
    let code = usize::from(reader.byte()?);
    let method = METHODS
        .get(code)
        .ok_or_else(|| Failure::invalid("unknown remote operation"))?;
    let mut args: Vec<_> = method.iter().map(|v| v.to_string()).collect();
    args.extend(reader.args()?);
    if args.len() > 4096 || args.iter().any(|arg| arg.contains('\0')) {
        return Err(Failure::invalid("invalid remote parameters"));
    }
    let req = parse(&args, home)?;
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
        let args: Vec<_> = words.iter().map(|v| v.to_string()).collect();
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
