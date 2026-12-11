//! ReGIS strings (`DCS Pm p ... ST`, see `crate::regis`): their bitmap is laid over the text
//! area, from the screen's top-left cell across every column and row, as a VT340 lays its 800 x
//! 480 graphics over its 80 x 24 text. Text and erasures don't paint over it; the next string
//! redraws it in place.

use super::Terminal;
use crate::parser::Params;
use crate::regis::{REGIS_HEIGHT, REGIS_WIDTH, Regis};

impl Terminal {
    /// Enables legacy CR-terminated reports for a trusted graphics consumer.
    /// Leave disabled for shells: CR can submit the current input line.
    pub fn set_regis_reports(&mut self, enabled: bool) {
        self.regis_reports = enabled;
        if let Some(regis) = &mut self.regis {
            regis.reports = enabled;
        }
    }

    pub(super) fn regis_start(&mut self, params: &Params) {
        let regis = self.regis.get_or_insert_with(|| Box::new(Regis::new()));
        regis.start(matches!(params.get(0), Some(1 | 3)));
        regis.reports = self.regis_reports;
    }

    pub(super) fn regis_put(&mut self, bytes: &[u8]) {
        let mut reply = Vec::new();
        if let Some(regis) = self.regis.as_mut() {
            regis.put(bytes, &mut reply);
        }
        if !reply.is_empty() {
            self.reply_bytes(&reply);
        }
    }

    pub(super) fn regis_finish(&mut self) {
        let Some(regis) = self.regis.as_mut() else {
            return;
        };
        let mut reply = Vec::new();
        regis.finish(&mut reply);
        let dirty = regis.take_dirty();
        if !reply.is_empty() {
            self.reply_bytes(&reply);
        }
        if dirty {
            self.show_regis();
        }
    }

    /// Places the bitmap, or redraws the one placed before if it is still there.
    fn show_regis(&mut self) {
        let Some(rgba) = self.regis.as_ref().map(|r| r.rgba()) else {
            return;
        };
        let screen = self.screen_index();
        let replaced = self
            .regis_image
            .is_some_and(|id| self.graphics.replace_pixels(screen, id, &rgba));
        if !replaced {
            let (cols, rows) = (self.cols() as u32, self.rows() as u32);
            let (top, cell) = (self.screen_top(), self.cell_size());
            let size = (REGIS_WIDTH as u32, REGIS_HEIGHT as u32);
            let id =
                self.graphics
                    .place_pixels(screen, (top, 0), size, rgba, (cols, rows), false, cell);
            self.regis_image = Some(id);
        }
        self.damage.mark_all();
    }
}
