//! Prompts: messages to the agent kept under a name, Red Pen's own and yours from `[[prompts]]` in the settings file,
//! for the Ask menu and the Agent panel's `/` menu.

use redpen_core::Settings;
use redpen_core::prompts::{self, About};

use crate::Core;

/// What a prompt is about, which says which conversation it goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PromptScope {
    /// The selected pull request, in its own conversation.
    Pull,
    /// All pull requests, in the conversation about them all.
    Queue,
}

/// A prompt, ready to send.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentPrompt {
    /// The Command that sends it in the GPUI app (`ask.review`), which names it here too.
    pub command: String,
    /// What the menus call it.
    pub name: String,
    /// What the `/` menu calls it: `review`, or yours by name, `check-the-migrations`.
    pub slash: String,
    /// What the agent is sent.
    pub text: String,
    pub scope: PromptScope,
}

#[uniffi::export]
impl Core {
    /// Every prompt, Red Pen's first and then yours, read from the settings file each time so an edit shows.
    pub fn prompts(&self) -> Vec<AgentPrompt> {
        let settings = Settings::load(&self.folder.join("settings.toml"));
        prompts::all(&settings.prompts)
            .into_iter()
            .map(|prompt| AgentPrompt {
                command: prompt.command.to_string(),
                slash: prompts::slash(&prompt),
                name: prompt.name,
                text: prompt.text,
                scope: match prompt.about {
                    About::Pull => PromptScope::Pull,
                    About::Queue => PromptScope::Queue,
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_pens_own_prompts_come_first_each_with_its_slash_name_and_scope() {
        let prompts = Core::in_memory().prompts();
        let review = &prompts[0];
        assert_eq!(review.command, "ask.review");
        assert_eq!(review.name, "Review It");
        assert_eq!(review.slash, "review");
        assert_eq!(review.scope, PromptScope::Pull);
        assert!(!review.text.is_empty());
        let triage = prompts
            .iter()
            .find(|prompt| prompt.command == "ask.triage")
            .expect("the triage prompt");
        assert_eq!(triage.scope, PromptScope::Queue);
        assert_eq!(triage.slash, "triage");
    }

    #[test]
    fn your_own_prompts_from_the_settings_file_follow_red_pens() {
        let folder =
            std::env::temp_dir().join(format!("redpen-ffi-prompts-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("settings.toml"),
            "[[prompts]]\nname = \"Check the Migrations\"\ntext = \"Check them.\"\nabout = \"queue\"\n",
        )
        .unwrap();
        let core = Core::over(
            redpen_core::database::Database::in_memory().unwrap(),
            folder.clone(),
        );
        let last = core.prompts().pop().expect("a prompt");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(last.command, "ask.own-1");
        assert_eq!(last.slash, "check-the-migrations");
        assert_eq!(last.text, "Check them.");
        assert_eq!(last.scope, PromptScope::Queue);
    }
}
