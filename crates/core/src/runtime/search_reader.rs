use super::{SearcherBackend, TerminalSearcher};
use crate::remote::{RemoteReply, read_line_texts};
use crate::{TerminalRenderCell, TerminalRenderText, TerminalViewportMetadata};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchReadError {
    Stale,
    Unavailable,
}

impl TerminalSearcher {
    pub fn search_metadata(&self) -> TerminalViewportMetadata {
        match &self.0 {
            SearcherBackend::Local(local) => local.search_metadata(),
            SearcherBackend::Remote(transport) => transport.state().render.metadata,
        }
    }

    pub fn same_terminal(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (SearcherBackend::Local(left), SearcherBackend::Local(right)) => {
                left.same_terminal(right)
            }
            (SearcherBackend::Remote(left), SearcherBackend::Remote(right)) => {
                Arc::ptr_eq(left, right)
            }
            _ => false,
        }
    }

    /// Read one bounded, inclusive range in the coordinates of `metadata`.
    /// A local visitor runs under the engine lock and must not call into it.
    pub fn visit_search_lines(
        &self,
        metadata: TerminalViewportMetadata,
        first: i32,
        last: i32,
        mut visitor: impl FnMut(i32, usize, &TerminalRenderCell),
    ) -> Result<(), SearchReadError> {
        let transport = match &self.0 {
            SearcherBackend::Local(local) => {
                return local.visit_search_lines(metadata.generation, first, last, visitor);
            }
            SearcherBackend::Remote(transport) => transport,
        };
        let state = transport.state();
        if state.render.metadata.generation != metadata.generation {
            return Err(SearchReadError::Stale);
        }
        let anchor = state.lines_scrolled;
        let cols = usize::from(metadata.cols);
        let bounds = (
            -(metadata.history_size as i32),
            i32::from(metadata.rows) - 1,
            cols,
        );
        let mut stale = false;
        let texts = read_line_texts(first, last, Some(anchor), |command| {
            let reply = transport.request_query(command).ok()?;
            if let RemoteReply::LineTexts(texts) = &reply
                && (texts.scrolled != anchor
                    || texts.bounds != bounds
                    || texts.rows != metadata.rows)
            {
                stale = true;
                return None;
            }
            Some(reply)
        });
        if stale || transport.state().render.metadata.generation != metadata.generation {
            return Err(SearchReadError::Stale);
        }
        let texts = texts
            .filter(|texts| {
                texts.first == first
                    && i64::try_from(texts.lines.len())
                        == Ok(i64::from(last) - i64::from(first) + 1)
            })
            .ok_or(SearchReadError::Unavailable)?;
        let mut cell = TerminalRenderCell::default();
        for (line, text) in (texts.first..).zip(&texts.lines) {
            for (col, chunk) in text.cells(cols).enumerate() {
                cell.text = TerminalRenderText::new(chunk);
                cell.wide_character_spacer = chunk.is_empty();
                visitor(line, col, &cell);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{
        RemoteCommand, RemoteHostReply, RemoteHostRequest, RemoteState, RemoteTransport,
    };
    use crate::{Terminal, TerminalEvent, TerminalSize};
    use std::sync::Mutex;

    struct SearchTransport {
        published: Arc<RemoteState>,
        host: Mutex<Terminal>,
    }

    impl RemoteTransport for SearchTransport {
        fn state(&self) -> Arc<RemoteState> {
            Arc::clone(&self.published)
        }

        fn request(&self, _: RemoteCommand) -> anyhow::Result<RemoteReply> {
            anyhow::bail!("history reads must not use the view's request connection")
        }

        fn request_query(&self, command: RemoteCommand) -> anyhow::Result<RemoteReply> {
            assert!(matches!(command, RemoteCommand::LineTexts { .. }));
            Ok(crate::remote::execute(
                &mut self.host.lock().unwrap(),
                command,
            ))
        }

        fn send(&self, _: RemoteCommand) {}
        fn take_events(&self) -> Vec<TerminalEvent> {
            Vec::new()
        }
        fn take_host_requests(&self) -> Vec<(u64, RemoteHostRequest)> {
            Vec::new()
        }
        fn reply_to_host(&self, _: u64, _: RemoteHostReply) {}
        fn has_pending_events(&self) -> bool {
            false
        }
        fn set_wakeup_enabled(&self, _: bool) {}
    }

    #[test]
    fn remote_search_reader_keeps_columns_and_rejects_an_unpublished_scroll() {
        let host = Terminal::new_display(
            TerminalSize {
                cols: 12,
                rows: 2,
                ..Default::default()
            },
            None,
        );
        host.hydrate_output("界note\r\ncurrent\r\nrecent".as_bytes());
        let transport = Arc::new(SearchTransport {
            published: Arc::new(RemoteState::capture(&host)),
            host: Mutex::new(host),
        });
        let searcher = Terminal::from_remote(transport.clone()).searcher();
        let metadata = searcher.search_metadata();
        let mut cells = Vec::new();
        searcher
            .visit_search_lines(metadata, -1, -1, |line, col, cell| {
                if col < 3 {
                    cells.push((line, col, cell.text.as_str().to_owned()));
                }
            })
            .unwrap();
        assert_eq!(
            cells,
            [
                (-1, 0, "界".into()),
                (-1, 1, "".into()),
                (-1, 2, "n".into())
            ]
        );

        transport.host.lock().unwrap().hydrate_output(b"\r\nnext");
        assert_eq!(
            searcher.visit_search_lines(metadata, -1, -1, |_, _, _| {
                panic!("must not visit cells from a shifted host reply");
            }),
            Err(SearchReadError::Stale)
        );
    }
}
