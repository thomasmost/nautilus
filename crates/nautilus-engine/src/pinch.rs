//! A touchpad's pinch magnifies the page about the pointer.
//!
//! Chromium has this of its own for a window it owns: the picture grows
//! under the fingers and the page is not laid out again (its *page
//! scale*, what a page reads as `visualViewport.scale`). A windowless
//! browser is given no gesture, and a pinch synthesised through DevTools
//! (`Input.synthesizePinchGesture`) is ignored there (seen 2026-12-10,
//! CEF 156). Two things do work, and this is built from them:
//! `Emulation.setPageScaleFactor` sets the scale, keeping the top left of
//! what is shown where it is, and `scrollIntoView` on an element moves
//! what is shown, the magnified part included, which `window.scrollTo`
//! does not. Setting the scale larger keeps the top left of what is
//! shown; setting it smaller may not, since what is shown must stay
//! inside the page's own viewport.
//!
//! So a pinch is rounds of two messages: the scale, then a script that
//! puts the point that was under the pointer back under it and answers
//! with what the page now shows ([`Seen`]). The scale is the page's to
//! keep: Chromium bounds it (at 3 on a desktop), resets it on a
//! navigation and brings it back with a history entry, so the engine
//! never assumes it. Each round starts from the last answer, and the
//! first from a script that only reads.
//! While an answer is awaited the gesture's factors multiply up
//! ([`Pinch`]), so a slow page gets fewer, larger rounds.

use std::time::{Duration, Instant};

/// The most a page is magnified: Chromium's own bound, so that what a
/// gesture asks for past it is not kept for the way back.
pub(crate) const MAX_SCALE: f64 = 3.0;

/// How long an answer is waited for before the gesture starts over.
pub(crate) const REPLY_WAIT: Duration = Duration::from_secs(1);

/// Below this a page being made smaller goes to its own size, so the
/// gesture ends at exactly 1.
const SNAP_BELOW: f64 = 1.02;

/// One view's pinch: what the gesture has asked for since the last
/// round, where, and the message whose answer is awaited.
#[derive(Debug)]
pub(crate) struct Pinch {
    pending: f64,
    /// The pointer, as fractions of the view's width and height.
    at: (f64, f64),
    waiting: Option<(i32, Instant)>,
}

impl Default for Pinch {
    fn default() -> Pinch {
        Pinch {
            pending: 1.0,
            at: (0.5, 0.5),
            waiting: None,
        }
    }
}

/// What a page shows: its scale, and the page's point at the top left of
/// what is shown (`visualViewport.pageLeft` and `pageTop`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seen {
    pub scale: f64,
    pub left: f64,
    pub top: f64,
}

/// A change of scale to carry out, about a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Round {
    /// What the page showed before the change.
    pub from: Seen,
    pub to: f64,
    pub at: (f64, f64),
}

impl Pinch {
    /// The gesture magnified by `factor` with the pointer at `at`.
    /// Returns whether to ask the page for its scale now: no answer is
    /// awaited (one that never came is given up after [`REPLY_WAIT`],
    /// with what the gesture had asked for until then).
    pub(crate) fn gesture(&mut self, factor: f64, at: (f64, f64), now: Instant) -> bool {
        if !(factor.is_finite() && factor > 0.0) {
            return false;
        }
        if let Some((_, since)) = self.waiting
            && now.duration_since(since) > REPLY_WAIT
        {
            *self = Pinch::default();
        }
        self.pending = (self.pending * factor).clamp(1.0 / MAX_SCALE, MAX_SCALE);
        self.at = (at.0.clamp(0.0, 1.0), at.1.clamp(0.0, 1.0));
        self.waiting.is_none()
    }

    /// A message was sent whose answer is the page's scale.
    pub(crate) fn sent(&mut self, id: i32, now: Instant) {
        self.waiting = Some((id, now));
    }

    /// The message could not be sent: the gesture starts over.
    pub(crate) fn failed(&mut self) {
        *self = Pinch::default();
    }

    /// The answer to message `id` is `seen` (`None` for one that could
    /// not be read). Returns the round to carry out next, if the gesture
    /// asked for a change meanwhile; an answer to any other message
    /// changes nothing.
    pub(crate) fn answered(&mut self, id: i32, seen: Option<Seen>) -> Option<Round> {
        if self.waiting.map(|(waiting, _)| waiting) != Some(id) {
            return None;
        }
        self.waiting = None;
        let pending = std::mem::replace(&mut self.pending, 1.0);
        let from = seen.filter(|s| s.scale.is_finite() && s.scale > 0.0)?;
        let mut to = (from.scale * pending).clamp(1.0, MAX_SCALE);
        if to < from.scale && to < SNAP_BELOW {
            to = 1.0;
        }
        ((to - from.scale).abs() > from.scale * 0.001).then_some(Round {
            from,
            to,
            at: self.at,
        })
    }
}

/// What the page shows, from the DevTools result of [`script`].
pub(crate) fn seen_of(success: bool, result: &[u8]) -> Option<Seen> {
    if !success {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(result).ok()?;
    if parsed.get("exceptionDetails").is_some() {
        return None;
    }
    let value = parsed.get("result")?.get("value")?;
    let number = |at: usize| value.get(at).and_then(|n| n.as_f64());
    Some(Seen {
        scale: number(0)?,
        left: number(1)?,
        top: number(2)?,
    })
}

/// The script of a round, evaluated after the scale was set: it puts the
/// point that was under the pointer before the change back under it, and
/// answers with what the page shows now. With no round it only answers.
///
/// The point is worked out from what the page showed before (the
/// round's `from`), not from where the change of scale left things. What
/// is shown is moved with `scrollIntoView` on an element put at the
/// place for the moment: the one call that moves the magnified part as
/// well as the page's own scroll.
pub(crate) fn script(round: Option<&Round>) -> String {
    let (fx, fy, from) = round.map_or(
        (
            0.0,
            0.0,
            Seen {
                scale: 0.0,
                left: 0.0,
                top: 0.0,
            },
        ),
        |r| (r.at.0, r.at.1, r.from),
    );
    format!(
        "(function(fx,fy,s0,l0,t0){{const v=visualViewport;try{{const s=v.scale;\
if(s0>0&&s!==s0&&document.documentElement){{\
const k=1/s0-1/s,x=Math.max(0,l0+fx*v.width*s*k),y=Math.max(0,t0+fy*v.height*s*k);\
const e=document.createElement('div');\
e.style.cssText='position:absolute;margin:0;border:0;padding:0;left:'+x+'px;top:'+y+'px;width:1px;height:1px;visibility:hidden;pointer-events:none';\
document.documentElement.appendChild(e);\
e.scrollIntoView({{block:'start',inline:'start',behavior:'instant'}});e.remove();}}\
}}catch(e){{}}return [v.scale,v.pageLeft,v.pageTop]}})({fx},{fy},{},{},{})",
        from.scale, from.left, from.top
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// A page at `scale`, showing from its (10, 20).
    fn seen(scale: f64) -> Option<Seen> {
        Some(Seen {
            scale,
            left: 10.0,
            top: 20.0,
        })
    }

    #[test]
    fn a_gesture_reads_the_scale_first_then_carries_out_what_added_up() {
        let now = Instant::now();
        let mut pinch = Pinch::default();
        // The first event asks for the scale; the ones before the answer
        // only add up, and the pointer's last place is the one used.
        assert!(pinch.gesture(1.1, (0.2, 0.3), now));
        pinch.sent(7, now);
        assert!(!pinch.gesture(1.1, (0.25, 0.5), now));
        // An answer to another message is not this one's.
        assert_eq!(pinch.answered(6, seen(3.0)), None);
        let round = pinch.answered(7, seen(2.0)).expect("a round");
        assert_eq!(Some(round.from), seen(2.0));
        assert!(close(round.to, 2.42));
        assert_eq!(round.at, (0.25, 0.5));
        // The round's own answer, with nothing asked meanwhile, ends it,
        // and the next event starts with a read again.
        pinch.sent(8, now);
        assert_eq!(pinch.answered(8, seen(2.42)), None);
        assert!(pinch.gesture(0.9, (0.5, 0.5), now));
    }

    #[test]
    fn the_scale_stays_between_the_pages_own_size_and_the_most() {
        let now = Instant::now();
        let ask = |from: f64, factor: f64| {
            let mut pinch = Pinch::default();
            pinch.gesture(factor, (0.5, 0.5), now);
            pinch.sent(1, now);
            pinch.answered(1, seen(from)).map(|r| r.to)
        };
        // Smaller than its own size is no change at all.
        assert_eq!(ask(1.0, 0.5), None);
        assert_eq!(ask(1.5, 0.5), Some(1.0));
        // Nearly its own size, on the way down, is its own size; on the
        // way up a small step is kept, or a slow pinch would never start.
        assert_eq!(ask(1.05, 0.97), Some(1.0));
        assert!(close(ask(1.0, 1.01).unwrap(), 1.01));
        assert_eq!(ask(2.0, 3.0), Some(MAX_SCALE));
        assert_eq!(ask(MAX_SCALE, 1.5), None);
        // A scale that could not be read moves nothing.
        let mut pinch = Pinch::default();
        pinch.gesture(2.0, (0.5, 0.5), now);
        pinch.sent(1, now);
        assert_eq!(pinch.answered(1, None), None);
        // What is no factor asks for nothing.
        assert!(!pinch.gesture(f64::NAN, (0.5, 0.5), now));
        assert!(!pinch.gesture(0.0, (0.5, 0.5), now));
    }

    #[test]
    fn an_answer_that_never_comes_is_given_up_with_what_was_asked() {
        let now = Instant::now();
        let mut pinch = Pinch::default();
        pinch.gesture(3.0, (0.5, 0.5), now);
        pinch.sent(1, now);
        assert!(!pinch.gesture(1.1, (0.5, 0.5), now + REPLY_WAIT));
        let later = now + REPLY_WAIT + Duration::from_millis(1);
        assert!(pinch.gesture(1.1, (0.5, 0.5), later));
        pinch.sent(2, later);
        // The late answer is nobody's; the new one starts from 1.1 alone.
        assert_eq!(pinch.answered(1, seen(1.0)), None);
        assert!(close(pinch.answered(2, seen(1.0)).unwrap().to, 1.1));
    }

    #[test]
    fn what_a_page_shows_is_read_from_a_result_and_from_nothing_else() {
        assert_eq!(
            seen_of(true, br#"{"result":{"type":"object","value":[2.5,10,20]}}"#),
            seen(2.5)
        );
        assert_eq!(seen_of(false, br#"{"result":{"value":[2.5,10,20]}}"#), None);
        assert_eq!(
            seen_of(
                true,
                br#"{"result":{"value":[2,10,20]},"exceptionDetails":{}}"#
            ),
            None
        );
        assert_eq!(seen_of(true, br#"{"result":{"value":[2,10]}}"#), None);
        assert_eq!(seen_of(true, br#"{"result":{"value":2}}"#), None);
        assert_eq!(seen_of(true, b"not json"), None);
    }

    #[test]
    fn the_script_carries_the_round_and_only_reads_without_one() {
        let round = Round {
            from: Seen {
                scale: 1.5,
                left: 100.0,
                top: 250.5,
            },
            to: 2.0,
            at: (0.25, 0.75),
        };
        assert!(script(Some(&round)).ends_with("(0.25,0.75,1.5,100,250.5)"));
        assert!(script(None).ends_with("(0,0,0,0,0)"));
    }
}
