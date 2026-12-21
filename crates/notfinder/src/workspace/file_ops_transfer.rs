//! Copies and moves from the workspace (spec 20, 15, 40 F08–F10): paste,
//! drops, Duplicate, Copy/Move to the other pane. Plans off the main
//! thread, asks about taken names, runs the transfer as a job, then
//! records it for undo, reports problems, selects the placed items in every
//! pane that shows them and flashes "Copied N items".

use std::path::{Path, PathBuf};

use gpui::{AppContext, Context, Window};
use nf_core::ops::journal::{copy_label, items, move_label};
use nf_core::ops::plan::{build_request, plan, questions, Answer, Disposition, Planned};
use nf_core::ops::transfer::{self, How, Item, NamePolicy, Request};
use nf_core::ops::{Mode, Outcome, Record};

use super::overlays::Placement;
use super::Workspace;
use crate::dialogs::conflict::{ConflictDialog, Question};
use crate::ops::{history, messages, run_job, SystemTrash};

/// The display name of a folder for labels.
pub(super) fn folder_name(path: &Path) -> String {
    nf_core::entry::display_name(path)
}

fn same_volume(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

impl Workspace {
    /// Copy or move `sources` into `dest`: plan, ask, run.
    pub(super) fn transfer_into(
        &mut self,
        groups: Vec<(Mode, Vec<PathBuf>)>,
        dest: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plan_dest = dest.clone();
        let planning = cx.background_executor().spawn(async move {
            groups
                .into_iter()
                .filter(|(_, sources)| !sources.is_empty())
                .map(|(mode, sources)| (mode, plan(&sources, &plan_dest, mode)))
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let groups = planning.await;
            this.update_in(cx, |ws, window, cx| {
                ws.ask_and_run(groups, dest, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Files dropped on a folder: same volume moves, another volume
    /// copies, ⌥ copies, ⌘ moves; decided per item (00-decisions #2).
    pub(super) fn drop_files(
        &mut self,
        paths: Vec<PathBuf>,
        dest: PathBuf,
        force: Option<Mode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let check_dest = dest.clone();
        let grouping = cx.background_executor().spawn(async move {
            let (mut copies, mut moves) = (Vec::new(), Vec::new());
            for path in paths {
                let mode = force.unwrap_or_else(|| {
                    if same_volume(&path, &check_dest) {
                        Mode::Move
                    } else {
                        Mode::Copy
                    }
                });
                match mode {
                    Mode::Copy => copies.push(path),
                    Mode::Move => moves.push(path),
                }
            }
            vec![(Mode::Move, moves), (Mode::Copy, copies)]
        });
        cx.spawn_in(window, async move |this, cx| {
            let groups = grouping.await;
            this.update_in(cx, |ws, window, cx| {
                ws.transfer_into(groups, dest, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn ask_and_run(
        &mut self,
        groups: Vec<(Mode, Vec<Planned>)>,
        dest: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = folder_name(&dest);
        let asked: Vec<Question> = groups
            .iter()
            .flat_map(|(_, planned)| planned.iter())
            .filter(|p| p.disposition == Disposition::Taken)
            .map(|p| Question {
                name: p.name.clone(),
                folder: folder.clone(),
            })
            .collect();
        if asked.is_empty() {
            self.run_groups(groups, dest, &[], cx);
            return;
        }
        let ws = cx.entity().downgrade();
        let dialog = cx.new(move |cx| {
            ConflictDialog::new(
                asked,
                move |answers, _window, cx| {
                    ws.update(cx, |ws, cx| ws.run_groups(groups, dest, &answers, cx))
                        .ok();
                },
                cx,
            )
        });
        self.show_overlay(dialog, Placement::Modal, window, cx);
    }

    fn run_groups(
        &mut self,
        groups: Vec<(Mode, Vec<Planned>)>,
        dest: PathBuf,
        answers: &[Answer],
        cx: &mut Context<Self>,
    ) {
        let mut offset = 0;
        for (mode, planned) in groups {
            let n = questions(&planned);
            let end = (offset + n).min(answers.len());
            let request = build_request(&planned, &answers[offset.min(end)..end], &dest, mode);
            offset += n;
            self.start_transfer(vec![request], None, cx);
        }
    }

    /// Run requests (of one mode) as one job.
    fn start_transfer(
        &mut self,
        requests: Vec<Request>,
        label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let requests: Vec<Request> = requests
            .into_iter()
            .filter(|r| !r.items.is_empty())
            .collect();
        let Some(first) = requests.first() else {
            return; // Nothing left to do: nothing happens.
        };
        let mode = first.mode;
        let count: usize = requests.iter().map(|r| r.items.len()).sum();
        let label =
            label.unwrap_or_else(|| messages::job_label(mode, count, &folder_name(&first.dest)));
        let ws = cx.entity().downgrade();
        run_job(
            cx,
            label,
            move |progress, cancel| {
                let mut merged = Outcome::default();
                for request in &requests {
                    let outcome = transfer::run(request, &SystemTrash, progress, cancel);
                    merged.placed.extend(outcome.placed);
                    merged.replaced.extend(outcome.replaced);
                    merged.problems.extend(outcome.problems);
                    merged.cancelled |= outcome.cancelled;
                    if merged.cancelled {
                        break;
                    }
                }
                merged
            },
            move |outcome, cx| {
                ws.update(cx, |ws, cx| ws.finish_transfer(mode, outcome, cx))
                    .ok();
            },
        );
    }

    fn finish_transfer(&mut self, mode: Mode, outcome: Outcome, cx: &mut Context<Self>) {
        let placed = outcome.placed.len();
        let partial = outcome
            .placed
            .iter()
            .any(|p| matches!(p.how, How::PartlyMoved { .. }));
        let label = if partial {
            "Partial move".to_string()
        } else {
            match mode {
                Mode::Copy => copy_label(placed),
                Mode::Move => move_label(placed),
            }
        };
        history::record(cx, Record::from_outcome(label, &outcome));
        if let Some(text) = messages::problems_text(&outcome.problems) {
            crate::notices::show_error(cx, text);
        } else if outcome.cancelled {
            crate::notices::show(
                cx,
                if placed > 0 {
                    format!(
                        "Cancelled; {} were already done and can be undone",
                        items(placed)
                    )
                } else {
                    "Cancelled".to_string()
                },
            );
        }
        if placed > 0 {
            let dests: Vec<PathBuf> = outcome.placed.iter().map(|p| p.dest.clone()).collect();
            self.select_in_panes(&dests, cx);
            crate::status_bar::flash(
                cx,
                messages::flash_label(mode, placed),
                crate::status_bar::FLASH_DURATION,
            );
        }
        self.refresh_panes(cx);
    }

    /// Paste the pasteboard's files into `into` (or the active folder):
    /// a copy, or a move after a cut or with `force_move` (⌥⌘V).
    pub(super) fn paste(
        &mut self,
        into: Option<PathBuf>,
        force_move: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let location = self.active_tab(cx).read(cx).location().clone();
        if into.is_none() && crate::listing::refuse_in_results(&location, cx) {
            return;
        }
        let Some(dest) = into.or_else(|| self.target_folder(cx)) else {
            return; // Paste is ignored where it doesn't apply (servers).
        };
        let sources = crate::platform::pasteboard::read_files();
        if sources.is_empty() {
            crate::notices::show(cx, "Nothing to paste");
            return;
        }
        let change_count = crate::platform::pasteboard::change_count();
        let was_cut =
            crate::ops::ops(cx).update(cx, |ops, cx| ops.take_cut_for(&sources, change_count, cx));
        let mode = if force_move || was_cut {
            Mode::Move
        } else {
            Mode::Copy
        };
        self.transfer_into(vec![(mode, sources)], dest, window, cx);
    }

    /// Duplicate each target beside itself ("name copy").
    pub(super) fn duplicate(&mut self, targets: Vec<PathBuf>, cx: &mut Context<Self>) {
        if targets.is_empty() {
            return;
        }
        let names: Vec<String> = targets.iter().map(|p| folder_name(p)).collect();
        let mut requests: Vec<Request> = Vec::new();
        for target in targets {
            let Some(parent) = target.parent().map(Path::to_path_buf) else {
                continue;
            };
            let item = Item {
                source: target,
                policy: NamePolicy::CopyName,
            };
            match requests.iter_mut().find(|r| r.dest == parent) {
                Some(request) => request.items.push(item),
                None => requests.push(Request {
                    items: vec![item],
                    dest: parent,
                    mode: Mode::Copy,
                }),
            }
        }
        self.start_transfer(requests, Some(messages::duplicate_label(&names)), cx);
    }
}
