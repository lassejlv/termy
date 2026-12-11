use rune::{Curve, Easing, Edge, El, Spring, Transition, Tx};

use crate::layout::Axis;

const REFLOW: Spring = Spring::new(0.24, 0.0);

pub fn reflow(tx: &mut Tx) {
    tx.animated();
    tx.motion(REFLOW);
    tx.color_motion(Spring::new(0.15, 0.0));
}

pub fn tab(el: El) -> El {
    el.motion(REFLOW)
        .transition(Transition::scale(0.96).combined(Transition::opacity()))
        .transition_motion(REFLOW, Spring::new(0.16, 0.0))
}

pub fn pane(el: El, axis: Option<Axis>) -> El {
    let edge = match axis {
        Some(Axis::Row) => Edge::Leading,
        Some(Axis::Column) => Edge::Top,
        None => return el.motion(REFLOW).transition(Transition::none()),
    };
    el.motion(REFLOW)
        .transition(Transition::reveal(edge))
        .transition_motion(REFLOW, Spring::new(0.18, 0.0))
}

pub fn overlay(el: El, dy: f32) -> El {
    el.instant_changes()
        .transition(Transition::offset(0.0, dy).combined(Transition::opacity()))
        .transition_motion(
            Curve::tween(0.15, Easing::EASE_OUT),
            Curve::tween(0.10, Easing::EASE_IN),
        )
}
