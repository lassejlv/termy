use super::{MAX_INTERMEDIATES, MAX_OSC_LEN, Parser, State, Utf8};
use crate::snapshot::{Reader, Result, Wire, Writer, check};

crate::snapshot::tags!(State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    ApcString,
    SosPmString
});
crate::snapshot::record!(
    Utf8 {
        codepoint,
        needed,
        lower,
        upper
    },
    |v| {
        v.needed <= 3
            && (v.needed == 0
                || (v.lower >= 0x80
                    && v.lower <= v.upper
                    && v.upper <= 0xbf
                    && v.codepoint <= (0x10ffff >> (v.needed * 6))))
    }
);

impl Wire for Parser {
    fn encode(&self, w: &mut Writer) {
        w.put(&self.state);
        w.put(&self.eight_bit);
        match self.state {
            State::Ground if self.utf8.needed == 0 => w.put(&Utf8::default()),
            State::Ground => w.put(&self.utf8),
            State::OscString | State::ApcString => {
                w.put(&self.osc_overflow);
                w.put(&self.osc);
            }
            State::DcsIgnore | State::CsiIgnore | State::DcsPassthrough | State::SosPmString => {}
            _ => {
                if !matches!(self.state, State::Escape | State::EscapeIntermediate) {
                    w.put(&self.params);
                    w.put(&self.param);
                    w.put(&self.param_open);
                    w.put(&self.param_sub);
                }
                w.put(&self.intermediate_len);
                w.raw(self.intermediates());
                w.put(&self.ignoring);
            }
        }
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let mut p = Self {
            state: r.get()?,
            eight_bit: r.get()?,
            ..Self::default()
        };
        match p.state {
            State::Ground => {
                p.utf8 = r.get()?;
                check(!p.eight_bit || p.utf8.needed == 0)?;
            }
            State::OscString | State::ApcString => {
                p.osc_overflow = r.get()?;
                let n = r.count(MAX_OSC_LEN)?;
                r.charge(n, 1)?;
                p.osc = r.take(n)?.to_vec();
            }
            State::DcsIgnore | State::CsiIgnore | State::DcsPassthrough | State::SosPmString => {}
            _ => {
                if !matches!(p.state, State::Escape | State::EscapeIntermediate) {
                    p.params = r.get()?;
                    p.param = r.get()?;
                    p.param_open = r.get()?;
                    p.param_sub = r.get()?;
                }
                p.intermediate_len = r.get()?;
                let len = p.intermediate_len as usize;
                check(len <= MAX_INTERMEDIATES)?;
                p.intermediates[..len].copy_from_slice(r.take(len)?);
                p.ignoring = r.get()?;
            }
        }
        Ok(p)
    }
}
