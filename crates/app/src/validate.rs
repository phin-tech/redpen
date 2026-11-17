//! Validate the Comment… (`changes.validate`, `⇧V`): asks an agent you choose there, its harness, model and effort,
//! whether the note or review comment moved to last is right, on a thread of its own (`redpen_mcp::validate`). Its
//! verdict is kept as a note under the comment, which, as any note, stays in Red Pen unless you promote it, and is added
//! to the pull request's conversation too. Several can run at once; quitting stops them.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use redpen_core::database::Database;
use redpen_core::notes::NewNote;
use redpen_core::validate::{self, Claim};
use redpen_core::{AgentKind, Chosen, Item, Validator};
use rust_i18n::t;
use typecase::settings::Choice;
use typecase_agent::{Setting, SettingKind, path};

use crate::view::MainView;
use crate::{agent, restore, settings};

/// Stops every validator still running when the app quits, so none writes a note after.
#[derive(Default)]
struct Stopping(Arc<AtomicBool>);

impl Global for Stopping {}

pub fn init(cx: &mut App) {
    cx.set_global(Stopping::default());
    cx.on_app_quit(|cx| {
        cx.global::<Stopping>().0.store(true, Ordering::Relaxed);
        async {}
    })
    .detach();
}

/// The agents that can be chosen: Red Pen's own, and the ACP agent if one's chosen in Settings.
fn agents(cx: &App) -> Vec<AgentKind> {
    let mut agents = vec![
        AgentKind::Claude,
        AgentKind::Pi,
        AgentKind::Omp,
        AgentKind::Pig,
    ];
    if settings::current(cx).acp.is_some() {
        agents.push(AgentKind::Acp);
    }
    agents
}

fn label(agent: AgentKind, cx: &App) -> String {
    match (agent, settings::current(cx).acp) {
        (AgentKind::Acp, Some(choice)) => choice.agent.label,
        _ => agent.label().to_string(),
    }
}

/// What the dialog has chosen, and what the agent chosen offers to choose from.
struct Picker {
    agent: AgentKind,
    chosen: Chosen,
    /// Its model and effort, with what each can be; none while it's being asked.
    offered: Option<Result<Vec<Setting>, String>>,
    _asking: Task<()>,
}

impl Picker {
    /// Asks `agent` what it offers, on a thread, since oh-my-pi and an ACP agent are started to say.
    fn choose_agent(&mut self, agent: AgentKind, chosen: Chosen, cx: &mut Context<Self>) {
        self.agent = agent;
        self.chosen = chosen.clone();
        self.offered = None;
        let acp = settings::current(cx).acp.map(|choice| choice.agent);
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            self.offered = Some(Err(
                t!("There's no home folder for the agent to work in.").into_owned()
            ));
            return cx.notify();
        };
        let folder = agent::folder(&home);
        let asking = cx.background_executor().spawn(async move {
            let search = path::search_path(&folder.join("bin"));
            typecase_agent::offered(agent, acp.as_ref(), &folder, &search, &chosen)
        });
        self._asking = cx.spawn(async move |this, cx| {
            let offered = asking.await;
            let _ = this.update(cx, |this, cx| {
                if this.agent == agent {
                    this.offered = Some(offered);
                    cx.notify();
                }
            });
        });
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let view = cx.entity();
        let row = |name: String, control: AnyElement| {
            h_flex()
                .gap_3()
                .child(div().w(rems(6.)).flex_shrink_0().text_sm().child(name))
                .child(control)
        };
        let agents = agents(cx);
        let agent_choice = {
            let view = view.clone();
            let listed = agents.clone();
            Choice::new(
                "validator-agent",
                agents.iter().map(|agent| label(*agent, cx)),
                agents.iter().position(|agent| *agent == self.agent),
            )
            .on_choose(move |at, _, cx| {
                let agent = listed[at];
                view.update(cx, |this, cx| {
                    this.choose_agent(agent, settings::current(cx).chosen(agent), cx)
                });
            })
        };
        let mut rows: Vec<AnyElement> =
            vec![row(t!("Agent").into_owned(), agent_choice.into_any_element()).into_any_element()];
        match &self.offered {
            None => rows.push(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(
                        t!(
                            "Asking %{agent} what it offers…",
                            agent = label(self.agent, cx)
                        )
                        .into_owned(),
                    )
                    .into_any_element(),
            ),
            Some(Err(why)) => rows.push(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(
                        t!("Its model and effort can't be chosen: %{why}", why = why).into_owned(),
                    )
                    .into_any_element(),
            ),
            Some(Ok(offered)) => {
                for setting in offered.iter().filter(|setting| {
                    matches!(setting.kind, SettingKind::Model | SettingKind::Effort)
                }) {
                    let kind = setting.kind;
                    let values: Vec<String> = setting
                        .choices
                        .iter()
                        .map(|choice| choice.value.clone())
                        .collect();
                    let names = std::iter::once(t!("Its own").into_owned()).chain(
                        setting.choices.iter().map(|choice| match &choice.provider {
                            Some(provider) => format!("{} ({provider})", choice.name),
                            None => choice.name.clone(),
                        }),
                    );
                    let at = self
                        .chosen
                        .of(kind)
                        .and_then(|value| values.iter().position(|one| one == value))
                        .map_or(0, |at| at + 1);
                    let view = view.clone();
                    let choice = Choice::new(
                        SharedString::from(format!("validator-{}", setting.id)),
                        names,
                        Some(at),
                    )
                    .on_choose(move |at, _, cx| {
                        let value = at.checked_sub(1).and_then(|at| values.get(at).cloned());
                        view.update(cx, |this, cx| {
                            this.chosen = this.chosen.clone().with(kind, value);
                            cx.notify();
                        });
                    });
                    rows.push(
                        row(setting.name.clone(), choice.into_any_element()).into_any_element(),
                    );
                }
            }
        }
        v_flex().gap_3().children(rows)
    }
}

/// Asks which agent to validate `claim` with, then starts it, telling `from` how it went.
pub fn ask(
    item: Item,
    claim: Claim,
    verdict: NewNote,
    from: WeakEntity<MainView>,
    window: &mut Window,
    cx: &mut App,
) {
    let (agent, chosen) = match restore::validator(cx) {
        Some(validator) if agents(cx).contains(&validator.agent) => {
            (validator.agent, validator.chosen)
        }
        _ => {
            let settings = settings::current(cx);
            (settings.agent, settings.chosen(settings.agent))
        }
    };
    let picker = cx.new(|cx| {
        let mut picker = Picker {
            agent,
            chosen: chosen.clone(),
            offered: None,
            _asking: Task::ready(()),
        };
        picker.choose_agent(agent, chosen, cx);
        picker
    });
    let about = t!(
        "A second agent checks what the comment on %{at} says against the code. Its verdict is a note under it, \
         which stays in Red Pen unless you promote it.",
        at = claim.at
    )
    .into_owned();
    window.open_dialog(cx, move |dialog, window, cx| {
        let muted = cx.theme().muted_foreground;
        let picker_on_ok = picker.clone();
        let (item, claim, verdict, from) =
            (item.clone(), claim.clone(), verdict.clone(), from.clone());
        dialog
            // In rems, so it grows with the text size in Settings.
            .w(rems(30.).to_pixels(window.rem_size()))
            .title(t!("Validate the Comment").into_owned())
            .child(
                v_flex()
                    .gap_4()
                    .child(div().text_sm().text_color(muted).child(about.clone()))
                    .child(picker.clone()),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("validate")
                                .primary()
                                .label(t!("Validate").into_owned()),
                        ),
                    ),
            )
            .on_ok(move |_, _, cx| {
                let picker = picker_on_ok.read(cx);
                let (agent, chosen) = (picker.agent, picker.chosen.clone());
                restore::set_validator(
                    Validator {
                        agent,
                        chosen: chosen.clone(),
                    },
                    cx,
                );
                start(
                    &item,
                    claim.clone(),
                    verdict.clone(),
                    agent,
                    chosen,
                    from.clone(),
                    cx,
                );
                true
            })
    });
}

/// Starts validating `claim` with `agent` on a thread of its own, keeping its verdict as `verdict` once it answers.
fn start(
    item: &Item,
    claim: Claim,
    mut verdict: NewNote,
    agent: AgentKind,
    chosen: Chosen,
    from: WeakEntity<MainView>,
    cx: &mut App,
) {
    let by = validate::by(agent, &chosen);
    let at = claim.at.clone();
    let (Some(home), Some(data), Ok(binary)) = (
        std::env::var_os("HOME").map(PathBuf::from),
        settings::file("data.sqlite"),
        std::env::current_exe(),
    ) else {
        return say(
            &from,
            t!("The comment can't be validated: there's no data for the agent to read.")
                .into_owned(),
            cx,
        );
    };
    let reviewer = redpen_mcp::Reviewer {
        settings: settings::current(cx),
        binary,
        folder: agent::folder(&home),
        conversations: settings::file("conversations"),
        stop: cx
            .try_global::<Stopping>()
            .map(|stopping| stopping.0.clone())
            .unwrap_or_default(),
    };
    say(
        &from,
        t!(
            "%{by} is validating the comment on %{at}…",
            by = by,
            at = at
        )
        .into_owned(),
        cx,
    );
    let (send, answered) = futures::channel::oneshot::channel();
    let item = item.clone();
    let named = by.clone();
    let spawned = std::thread::Builder::new()
        .name("validator".into())
        .spawn(move || {
            // Its own connection, since the app's isn't shared between threads.
            let answer = Database::open(&data)
                .map_err(|error| error.to_string())
                .and_then(|database| {
                    let answer =
                        redpen_mcp::validate(&database, &reviewer, &item, &claim, (agent, chosen))?;
                    verdict.body = validate::reply(&answer);
                    verdict.by = named;
                    database
                        .add_note(&verdict)
                        .map_err(|error| error.to_string())?;
                    Ok(validate::verdict(&answer))
                });
            let _ = send.send(answer);
        });
    if let Err(error) = spawned {
        return say(
            &from,
            t!(
                "The comment can't be validated: %{error}",
                error = error.to_string()
            )
            .into_owned(),
            cx,
        );
    }
    cx.spawn(async move |cx| {
        let answer = answered.await.unwrap_or_else(|_| Err(t!("it stopped unexpectedly").into_owned()));
        let said = match answer {
            Ok(Some(verdict)) => t!(
                "%{by} finds the comment on %{at} %{verdict}. Its reasons are in a note under it.",
                by = by,
                at = at,
                verdict = verdict.word()
            ),
            Ok(None) => t!("%{by} couldn't decide about the comment on %{at}. What it said is in a note under it.", by = by, at = at),
            Err(why) => t!("%{by} couldn't validate the comment on %{at}: %{why}", by = by, at = at, why = why),
        }
        .into_owned();
        tracing::info!("validate: {said}");
        cx.update(|cx| say(&from, said, cx));
    })
    .detach();
}

/// Tells the window that asked how it's going, or, if it's gone, redraws the rest.
fn say(from: &WeakEntity<MainView>, said: String, cx: &mut App) {
    if from.update(cx, |view, cx| view.say(said, cx)).is_err() {
        cx.refresh_windows();
    }
}
