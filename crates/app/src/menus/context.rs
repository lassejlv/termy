//! A pane's right-click menu: Copy, Paste and Select All, splitting and closing the pane,
//! Clear and Find, and Open Link and Copy Link over a link, each with its chord. A right-click
//! the application asked for (mouse reporting) goes to it instead; Shift+right-click opens the
//! menu anyway (`mouse`).

use rune::{PointerPress, PopupItem, PopupMenu, Tx};
use termy_engine::Point;
use termy_engine::config::{Action, Keybindings};
use termy_engine::detect::{DetectOptions, Kind};

use crate::app::Term;
use crate::links::Target;

const OPEN_LINK: &str = "open_link";
const COPY_LINK: &str = "copy_link";

/// The link a right-click landed on.
#[derive(Clone, Debug, PartialEq)]
enum Link {
    /// An OSC 8 hyperlink's URI.
    Hyperlink(String),
    /// A URL in the text, or a path the pointer found on disk.
    Detected(Target),
}

impl Link {
    fn text(&self) -> String {
        match self {
            Link::Hyperlink(uri) => uri.clone(),
            Link::Detected(Target::Url(url)) => url.clone(),
            Link::Detected(Target::Path { path, .. }) => path.clone(),
        }
    }
}

/// The right-click at `at` ended: opens the menu for the cell it went down on, unless the
/// application took the click.
pub fn open(s: &mut Term, at: PointerPress, tx: &mut Tx) {
    let Some(cell) = s.pane_mut().pointer.menu.take() else {
        return;
    };
    tx.instant();
    let id = s.pane().id;
    let link = s.link_under(cell);
    let selected = s.selection().is_some_and(|sel| sel.range().is_some());
    let menu = menu(&s.config.keybindings, selected, link.is_some());
    tx.popup_menu(menu, at, move |s: &mut Term, picked, tx| {
        if let Some(picked) = picked
            && s.any_pane(id).is_some()
        {
            s.on_pane(id, |s| pick(s, picked, link.as_ref(), tx));
        }
    });
}

fn menu(keys: &Keybindings, selected: bool, link: bool) -> PopupMenu {
    let item = |title: &str, action: Action| {
        let item = PopupItem::new(action.name(), title);
        match super::shortcut(keys, action) {
            Some(shortcut) => item.key_equivalent(shortcut),
            None => item,
        }
    };
    let mut menu = PopupMenu::new();
    if link {
        menu = menu
            .item(PopupItem::new(OPEN_LINK, "Open Link"))
            .item(PopupItem::new(COPY_LINK, "Copy Link"))
            .separator();
    }
    menu.item(item("Copy", Action::Copy).enabled(selected))
        .item(item("Paste", Action::Paste))
        .item(item("Select All", Action::SelectAll))
        .separator()
        .item(item("Split Right", Action::SplitRight))
        .item(item("Split Down", Action::SplitDown))
        .separator()
        .item(item("Clear", Action::ClearScreen))
        .item(item("Find…", Action::Search))
        .separator()
        .item(item("Close Pane", Action::ClosePane))
}

fn pick(s: &mut Term, picked: &str, link: Option<&Link>, tx: &mut Tx) {
    match (picked, link) {
        (OPEN_LINK, Some(Link::Hyperlink(uri))) => crate::mouse::open(uri, tx),
        (OPEN_LINK, Some(Link::Detected(target))) => s.open_target(target, tx),
        (COPY_LINK, Some(link)) => tx.copy(link.text()),
        _ => {
            if let Some(action) = Action::from_name(picked) {
                s.touch(tx);
                s.run(action, tx);
            }
        }
    }
}

impl Term {
    /// The link at viewport cell `cell`: an OSC 8 hyperlink, a URL in the text, or the path
    /// the pointer found there on disk with the open modifier held.
    fn link_under(&mut self, cell: (u16, u16)) -> Option<Link> {
        if let Some(link) = self.link_at(cell) {
            return Some(Link::Hyperlink(link.uri().to_owned()));
        }
        let urls = DetectOptions {
            urls: self.config.links.detect_urls,
            paths: false,
        };
        let url = self
            .pane_mut()
            .backend
            .with_terminal(|t| {
                let line = t.viewport_line(cell.1);
                t.detect_at(Point { line, col: cell.0 }, urls)
            })
            .flatten()
            .filter(|d| d.kind == Kind::Url);
        if let Some(url) = url {
            return Some(Link::Detected(Target::Url(url.target)));
        }
        let at = self.point(cell.0, cell.1)?;
        let found = self.pane().links.link.as_ref()?;
        (found.start <= at && at <= found.end).then(|| Link::Detected(found.target.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::PopupEntry;

    fn ids(menu: &PopupMenu) -> Vec<&str> {
        menu.entries()
            .iter()
            .map(|e| match e {
                PopupEntry::Item(item) => item.id(),
                _ => "-",
            })
            .collect()
    }

    #[test]
    fn link_items_show_over_a_link_and_copy_needs_a_selection() {
        let keys = Keybindings::default();
        let plain = menu(&keys, false, false);
        assert_eq!(
            ids(&plain),
            [
                "copy",
                "paste",
                "select_all",
                "-",
                "split_right",
                "split_down",
                "-",
                "clear_screen",
                "search",
                "-",
                "close_pane"
            ]
        );
        assert!(!plain.find("copy").unwrap().is_enabled());
        assert!(
            plain
                .find("paste")
                .unwrap()
                .key_equivalent_shortcut()
                .is_some()
        );
        let linked = menu(&keys, true, true);
        assert_eq!(ids(&linked)[..4], [OPEN_LINK, COPY_LINK, "-", "copy"]);
        assert!(linked.find("copy").unwrap().is_enabled());
    }
}
