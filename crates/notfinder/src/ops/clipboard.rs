//! Copy, Cut and the pending cut (spec 20 "Copy, Cut and the pasteboard").
//!
//! Files go to the general pasteboard as file URLs. A cut is honoured only
//! while the pasteboard still holds exactly the cut files: NotFinder
//! remembers the pasteboard's change count at the time of the cut, so a
//! later Copy (here or in any other app) turns the next paste back into an
//! ordinary copy.

use std::path::PathBuf;

use std::time::Duration;

use gpui::Context;

use super::Ops;

/// How often a pending cut checks whether the pasteboard still holds it.
const CUT_WATCH: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct CutState {
    pub paths: Vec<PathBuf>,
    pub change_count: isize,
}

impl Ops {
    /// Put `paths` on the pasteboard as files; `cut` marks them for a move.
    pub fn put_files(&mut self, paths: Vec<PathBuf>, cut: bool, cx: &mut Context<Self>) {
        let change_count = crate::platform::pasteboard::write_files(&paths);
        crate::status_bar::set_cut_count(cx, if cut { paths.len() } else { 0 });
        self.cut = cut.then_some(CutState {
            paths,
            change_count,
        });
        if cut {
            self.watch_cut(cx);
        }
        cx.notify();
    }

    /// While a cut is pending, notice when another app (or a Copy here)
    /// replaces the pasteboard: the cut is then void and its pill goes.
    fn watch_cut(&mut self, cx: &mut Context<Self>) {
        self.cut_watch = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(CUT_WATCH).await;
            let pending = this
                .update(cx, |ops, cx| {
                    if ops.current_cut().is_none() && ops.cut.take().is_some() {
                        crate::status_bar::set_cut_count(cx, 0);
                    }
                    ops.cut.is_some()
                })
                .unwrap_or(false);
            if !pending {
                break;
            }
        }));
    }

    /// The pending cut, if the pasteboard still holds it.
    pub fn current_cut(&self) -> Option<&CutState> {
        self.cut
            .as_ref()
            .filter(|cut| cut.change_count == crate::platform::pasteboard::change_count())
    }

    /// Whether a paste of `sources` should move them (they are the pending
    /// cut). Clears the cut either way once a paste consumed it.
    pub fn take_cut_for(
        &mut self,
        sources: &[PathBuf],
        change_count: isize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(cut) = self.cut.take() else {
            return false;
        };
        self.cut_watch = None;
        crate::status_bar::set_cut_count(cx, 0);
        cx.notify();
        let mut a = cut.paths.clone();
        let mut b = sources.to_vec();
        a.sort();
        b.sort();
        cut.change_count == change_count && a == b
    }
}
