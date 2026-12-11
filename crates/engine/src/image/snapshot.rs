use super::*;
use crate::snapshot::{Reader, Result, Wire, Writer, check, limit};

crate::snapshot::record!(Command {
    action,
    delete,
    medium,
    compressed,
    format,
    more,
    id,
    number,
    placement,
    quiet,
    x,
    y,
    w,
    h,
    width,
    height,
    size,
    offset,
    cols,
    rows,
    cell_x,
    cell_y,
    z,
    cursor,
    unicode,
    parent,
    parent_placement,
    parent_x,
    parent_y
});
crate::snapshot::record!(placement::Placement {
    image,
    client_id,
    serial,
    line,
    col,
    req_cols,
    req_rows,
    cols,
    rows,
    cell_x,
    cell_y,
    src,
    z,
    is_virtual,
    parent,
    parent_offset,
    sixel,
    size
});
crate::snapshot::record!(placement::Rect { x, y, w, h });
crate::snapshot::tags!(store::Animation {
    Stopped,
    Loading,
    Running
});
crate::snapshot::record!(store::Frame { gap, rgba });
crate::snapshot::record!(store::Image {
    screen,
    client_id,
    client_number,
    width,
    height,
    frames,
    current,
    animation,
    max_loops,
    loops,
    shown_at,
    used,
    version,
    order
});
crate::snapshot::record!(
    Upload {
        cmd,
        screen,
        data,
        frame,
        target,
        order
    },
    |v| v.screen < 2 && v.cmd.medium == b'd' && v.order.0 < (1 << 62)
);
crate::snapshot::record!(SixelUpload { decoder, line, col }, |v| v
    .line
    .unsigned_abs()
    < (1 << 62));

impl Wire for ImageId {
    fn encode(&self, w: &mut Writer) {
        w.put(&self.0);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.get::<u64>()?;
        check((1..1 << 62).contains(&id))?;
        Ok(Self(id))
    }
}

impl Graphics {
    pub(crate) fn save(&self, w: &mut Writer) {
        self.store.save(w);
        w.put(&self.serial);
        w.put(&self.generation);
        for ps in &self.placements {
            w.charge(ps.len(), 96);
        }
        w.put(&self.placements);
        w.put(&self.unloaded);
        w.put(&self.upload);
        w.put(&self.sixel);
        w.put(&self.iterm);
    }

    pub(crate) fn load(&mut self, r: &mut Reader<'_>) -> Result<()> {
        self.store.load(r)?;
        self.serial = r.get()?;
        self.generation = r.get()?;
        check(self.serial < 1 << 62 && self.generation < 1 << 62)?;
        for screen in 0..2 {
            let n = r.count(MAX_PLACEMENTS)?;
            r.charge(n, size_of::<Placement>() + 96)?;
            let mut parents = std::collections::HashMap::new();
            for _ in 0..n {
                let p = r.get::<Placement>()?;
                let image = self
                    .store
                    .get(p.image)
                    .ok_or(crate::SnapshotError::Invalid)?;
                check(image.screen == screen && (1..=self.serial).contains(&p.serial))?;
                check(p.line.unsigned_abs() < 1 << 62 && p.col.unsigned_abs() < 1 << 28)?;
                check(
                    p.src.w <= image.width.saturating_sub(p.src.x)
                        && p.src.h <= image.height.saturating_sub(p.src.y),
                )?;
                check(p.cell_x <= u16::MAX as u32 && p.cell_y <= u16::MAX as u32)?;
                if p.sixel {
                    check(
                        p.src.x <= image.width
                            && p.src.y <= image.height
                            && p.cols <= MAX_SIDE
                            && p.rows <= MAX_SIDE,
                    )?;
                }
                check(parents.insert((p.image, p.serial), p.parent).is_none())?;
                self.placements[screen].push(p);
            }
            for &parent in parents.values() {
                let mut ancestor = parent;
                for _ in 0..8 {
                    let Some(key) = ancestor else { break };
                    ancestor = *parents.get(&key).ok_or(crate::SnapshotError::Invalid)?;
                }
                check(ancestor.is_none())?;
            }
            self.recount(screen);
        }
        self.unloaded = r.get()?;
        r.blob_limit = self.limit().saturating_add(1024);
        self.upload = r.get()?;
        r.blob_limit = self.limit();
        self.sixel = r.get()?;
        self.iterm = r.get()?;
        let budget = self.limit();
        if let Some(up) = &self.upload {
            check(load::check_start(&up.cmd).is_ok() && up.cmd.more)?;
            limit(up.data.len() <= load::direct_limit(&up.cmd, budget))?;
            if let Some(id) = up.target {
                let target = self.store.get(id).ok_or(crate::SnapshotError::Invalid)?;
                check(
                    target.screen == up.screen
                        && (1..=target.frames.len() + 1).contains(&(up.frame as usize)),
                )?;
            } else {
                check(up.frame == 0)?;
            }
        }
        if let Some(six) = &mut self.sixel {
            six.decoder.restore_limit(budget)?;
        }
        limit(self.iterm.as_ref().is_none_or(|it| it.data.len() <= budget))?;
        Ok(())
    }
}
