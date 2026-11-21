//! What can be done to a pull request on its Forge from Red Pen (`pull.*`, Pull Request › On the Forge, `Space p c`):
//! close it with a note, reopen it, comment, approve or ask for changes, merge it now or when it's ready, bring it up
//! to date with its base, mark it ready for review or a draft again, ask for reviewers and change its labels
//! (`redpen_forges::act`). Each acts on the pull request a Command does, the open one's or the selected row's, asks
//! for what it needs in a dialog, and refreshes that one pull request once it's done.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, v_flex};
use gpui_kit::*;
use redpen_core::notes::Review;
use redpen_core::{Pull, Verdict};
use redpen_forges::{Action, MergeMethod};
use rust_i18n::t;

use crate::database;

/// Hears how an action went: what to say, or why it failed.
type Done = Rc<dyn Fn(anyhow::Result<String>, &mut App)>;

/// What's done, once asked for: an action on the Forge, or a review with no lines.
enum Doing {
    Act(Action),
    Review(Review),
}

/// Runs the pull request Command `name` on `pull`, asking first for what it needs. `done` hears how it went, once
/// it's been done or failed, to say so and refresh it.
pub fn run(
    name: &str,
    pull: Pull,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(anyhow::Result<String>, &mut App) + 'static,
) {
    let done = Rc::new(done);
    let label = format!("{}#{}", pull.repo, pull.number);
    let go = {
        let pull = pull.clone();
        let done = done.clone();
        Rc::new(move |doing: Doing, cx: &mut App| perform(pull.clone(), doing, done.clone(), cx))
    };
    let act = |action: Action| {
        let go = go.clone();
        move |cx: &mut App| go(Doing::Act(action.clone()), cx)
    };
    match name {
        "pull.close" => {
            let go = go.clone();
            ask(
                t!("Close %{pull}", pull = label).into_owned(),
                t!("Why, for the author (optional)").into_owned(),
                t!("Close").into_owned(),
                false,
                window,
                cx,
                move |note, cx| {
                    go(
                        Doing::Act(Action::Close {
                            note: (!note.trim().is_empty()).then_some(note),
                        }),
                        cx,
                    );
                },
            );
        }
        "pull.reopen" => act(Action::Reopen)(cx),
        "pull.comment" => {
            let go = go.clone();
            ask(
                t!("Comment on %{pull}", pull = label).into_owned(),
                t!("Your comment, in Markdown").into_owned(),
                t!("Comment").into_owned(),
                true,
                window,
                cx,
                move |body, cx| go(Doing::Act(Action::Comment(body)), cx),
            );
        }
        "pull.approve" | "pull.request-changes" => {
            let approve = name == "pull.approve";
            let go = go.clone();
            ask(
                if approve {
                    t!("Approve %{pull}", pull = label)
                } else {
                    t!("Request Changes to %{pull}", pull = label)
                }
                .into_owned(),
                if approve {
                    t!("A word with it (optional)")
                } else {
                    t!("What should change")
                }
                .into_owned(),
                if approve {
                    t!("Approve")
                } else {
                    t!("Request Changes")
                }
                .into_owned(),
                !approve,
                window,
                cx,
                move |body, cx| {
                    let verdict = if approve {
                        Verdict::Approved
                    } else {
                        Verdict::ChangesRequested
                    };
                    go(
                        Doing::Review(Review {
                            body,
                            verdict,
                            comments: vec![],
                        }),
                        cx,
                    );
                },
            );
        }
        "pull.squash" | "pull.merge" | "pull.rebase" | "pull.auto-merge" => {
            let (method, title) = match name {
                "pull.squash" => (
                    MergeMethod::Squash,
                    t!("Squash and Merge %{pull}?", pull = label),
                ),
                "pull.rebase" => (
                    MergeMethod::Rebase,
                    t!("Rebase and Merge %{pull}?", pull = label),
                ),
                "pull.auto-merge" => (
                    MergeMethod::Squash,
                    t!("Squash and Merge %{pull} When It's Ready?", pull = label),
                ),
                _ => (MergeMethod::Merge, t!("Merge %{pull}?", pull = label)),
            };
            let action = if name == "pull.auto-merge" {
                Action::AutoMerge(method)
            } else {
                Action::Merge(method)
            };
            let detail = if name == "pull.auto-merge" {
                t!("The Forge merges it once its checks pass and it has the approvals it needs.")
            } else {
                t!(
                    "“%{title}” is merged into %{base} at the commit Red Pen last saw.",
                    title = pull.title,
                    base = pull.base
                )
            };
            confirm(
                title.into_owned(),
                detail.into_owned(),
                window,
                cx,
                act(action),
            );
        }
        "pull.update-branch" => act(Action::UpdateBranch)(cx),
        "pull.ready" => act(Action::ReadyForReview)(cx),
        "pull.draft" => act(Action::BackToDraft)(cx),
        "pull.reviewers" => {
            let go = go.clone();
            ask(
                t!("Ask for Reviews of %{pull}", pull = label).into_owned(),
                t!("Logins, and teams as org/team, with spaces or commas between").into_owned(),
                t!("Ask").into_owned(),
                true,
                window,
                cx,
                move |typed, cx| go(Doing::Act(Action::RequestReviewers(words(&typed))), cx),
            );
        }
        "pull.label" | "pull.unlabel" => {
            let adding = name == "pull.label";
            let has: Vec<String> = pull.labels.iter().map(|label| label.name.clone()).collect();
            let go = go.clone();
            let hint = if has.is_empty() {
                t!("Labels, with commas between").into_owned()
            } else {
                t!(
                    "Labels, with commas between. On it: %{labels}",
                    labels = has.join(", ")
                )
                .into_owned()
            };
            ask(
                if adding {
                    t!("Label %{pull}", pull = label)
                } else {
                    t!("Take Labels off %{pull}", pull = label)
                }
                .into_owned(),
                hint,
                if adding { t!("Add") } else { t!("Take Off") }.into_owned(),
                true,
                window,
                cx,
                move |typed, cx| {
                    let typed: Vec<String> = typed
                        .split(',')
                        .map(|label| label.trim().to_string())
                        .filter(|label| !label.is_empty())
                        .collect();
                    go(
                        Doing::Act(Action::SetLabels(relabelled(&has, &typed, adding))),
                        cx,
                    );
                },
            );
        }
        _ => {}
    }
}

/// The logins and teams typed, with spaces or commas between, an `@` before one left off.
fn words(typed: &str) -> Vec<String> {
    typed
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(|word| word.trim_start_matches('@').to_string())
        .filter(|word| !word.is_empty())
        .collect()
}

/// The labels a pull request with `has` ends with, `typed` added or taken off, in any case.
fn relabelled(has: &[String], typed: &[String], adding: bool) -> Vec<String> {
    let typed_has = |label: &String| typed.iter().any(|typed| typed.eq_ignore_ascii_case(label));
    if adding {
        let mut labels = has.to_vec();
        for label in typed {
            if !labels.iter().any(|had| had.eq_ignore_ascii_case(label)) {
                labels.push(label.clone());
            }
        }
        labels
    } else {
        has.iter()
            .filter(|label| !typed_has(label))
            .cloned()
            .collect()
    }
}

/// Does `doing` to `pull` off the main thread, then tells `done`.
fn perform(pull: Pull, doing: Doing, done: Done, cx: &mut App) {
    let Some(account) = database::accounts(cx)
        .into_iter()
        .find(|account| account.id == pull.account)
    else {
        done(
            Err(anyhow::anyhow!(
                t!("The Account this pull request came from is gone.").into_owned()
            )),
            cx,
        );
        return;
    };
    let name = format!("{}#{}", pull.repo, pull.number);
    let task = cx.background_spawn(async move {
        match doing {
            Doing::Act(action) => {
                redpen_forges::act(&account, &pull, &action)?;
                Ok(format!("{name} {}.", action.done()))
            }
            Doing::Review(review) => {
                let approved = review.verdict == Verdict::Approved;
                redpen_forges::post_review(&account, &pull, &review)?;
                Ok(if approved {
                    format!("{name} approved.")
                } else {
                    format!("Changes asked for on {name}.")
                })
            }
        }
    });
    cx.spawn(async move |cx| {
        let said = task.await;
        cx.update(|cx| done(said, cx));
    })
    .detach();
}

/// Asks for text, `needed` or not, and gives `give` what's typed once the button's pressed. A note can run to several
/// lines, so Return makes a new line and ⌘Return gives it, as the button does.
fn ask(
    title: String,
    placeholder: String,
    button: String,
    needed: bool,
    window: &mut Window,
    cx: &mut App,
    give: impl Fn(String, &mut App) + 'static,
) {
    // The placeholder says what's asked, so it's the field's name as well.
    let field_name = placeholder.clone();
    let text = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(3, 12)
            .placeholder(placeholder)
    });
    let give = Rc::new(give);
    // The button and ⌘Return can both arrive, and an action done twice is a comment posted twice.
    let given = Rc::new(Cell::new(false));
    let keep = {
        let text = text.clone();
        Rc::new(move |_: &mut Window, cx: &mut App| {
            if given.get() {
                return true;
            }
            let typed = text.read(cx).value().trim().to_string();
            if needed && typed.is_empty() {
                return false;
            }
            given.set(true);
            give(typed, cx);
            true
        })
    };
    {
        let keep = keep.clone();
        window
            .subscribe(
                &text,
                cx,
                move |_, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } if keep(window, cx) => window.close_dialog(cx),
                    InputEvent::Change if needed => window.refresh(),
                    _ => {}
                },
            )
            .detach();
    }
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            text.read(cx).focus_handle(cx).focus(window, cx);
        }
        let keep = keep.clone();
        let muted = cx.theme().muted_foreground;
        let empty = needed && text.read(cx).value().trim().is_empty();
        dialog
            // In rems, so it grows with the text size in Settings.
            .w(rems(32.).to_pixels(window.rem_size()))
            .title(title.clone())
            .child(
                v_flex()
                    .gap_2()
                    .child(crate::form::field(
                        field_name.clone(),
                        Textarea::new(&text),
                        cx,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(t!("⌘↩ to send").into_owned()),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("act")
                                .primary()
                                .disabled(empty)
                                .label(button.clone()),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| keep(window, cx))
    });
}

/// Asks before doing what can't be undone from Red Pen, such as a merge.
fn confirm(
    title: String,
    detail: String,
    window: &mut Window,
    cx: &mut App,
    yes: impl Fn(&mut App) + 'static,
) {
    crate::confirm::confirm(
        title,
        detail,
        t!("Merge").into_owned(),
        false,
        window,
        cx,
        move |_, cx| yes(cx),
    );
}

#[cfg(test)]
mod tests {
    use super::{relabelled, words};

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn reviewers_are_read_with_spaces_or_commas_and_an_at_sign_left_off() {
        assert_eq!(
            words("@ana, bo  acme/platform"),
            strings(&["ana", "bo", "acme/platform"])
        );
    }

    #[test]
    fn labels_are_added_once_and_taken_off_in_any_case() {
        let has = strings(&["bug", "ui"]);
        assert_eq!(
            relabelled(&has, &strings(&["UI", "p1"]), true),
            strings(&["bug", "ui", "p1"])
        );
        assert_eq!(
            relabelled(&has, &strings(&["BUG"]), false),
            strings(&["ui"])
        );
    }
}
