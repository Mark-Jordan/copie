//! Slash-command catalog ported from the Jcode TUI. Keep command names and help in sync.

#[derive(Clone, Copy)]
pub(crate) struct RegisteredCommand {
    pub(crate) name: &'static str,
    pub(crate) help: &'static str,
    pub(crate) hidden: bool,
}

impl RegisteredCommand {
    const fn public(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            hidden: false,
        }
    }

    const fn remote(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            hidden: false,
        }
    }

    const fn hidden(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            hidden: true,
        }
    }
}

pub(crate) const REGISTERED_COMMANDS: &[RegisteredCommand] = &[
    RegisteredCommand::public("/help", "Show help and keyboard shortcuts"),
    RegisteredCommand::public("/?", "Show help and keyboard shortcuts"),
    RegisteredCommand::public("/commands", "Alias for /help"),
    RegisteredCommand::public("/model", "List or switch models"),
    RegisteredCommand::public("/models", "Alias for /model"),
    RegisteredCommand::public("/todos", "Show the session todo list as a card in the chat"),
    RegisteredCommand::hidden("/todo", "Alias for /todos"),
    RegisteredCommand::public("/git", "Show git status for the session working directory"),
    RegisteredCommand::public("/colors", "List or change Desktop color themes"),
    RegisteredCommand::hidden("/color", "Alias for /colors"),
    RegisteredCommand::public("/hotkeys", "List registered Desktop hotkeys and contexts"),
    RegisteredCommand::public("/commit", "Make logical commits from current changes"),
    RegisteredCommand::public("/commit-push", "Make logical commits from current changes, then push"),
    RegisteredCommand::hidden("/commit-and-push", "Alias for /commit-push"),
    RegisteredCommand::public("/effort", "Set reasoning effort (none/minimal/low/medium/high/xhigh/max)"),
    RegisteredCommand::public("/fast", "Toggle fast mode"),
    RegisteredCommand::public("/alignment", "Show/change default text alignment"),
    RegisteredCommand::public("/thinking-display", "Show/hide the model's thinking text (off/full/current)"),
    RegisteredCommand::hidden("/thinking", "Alias for /thinking-display"),
    RegisteredCommand::hidden("/reasoning", "Alias for /thinking-display"),
    RegisteredCommand::public("/cancel", "Cancel the current prompt or operation"),
    RegisteredCommand::public("/clear", "Clear conversation history"),
    RegisteredCommand::public("/cls", "Clear the view only, keeping context"),
    RegisteredCommand::hidden("/clear-view", "Alias for /cls"),
    RegisteredCommand::public("/compact", "Compact context"),
    RegisteredCommand::public("/version", "Show current version"),
    RegisteredCommand::public("/info", "Show session info and tokens"),
    RegisteredCommand::public("/keys", "List Desktop keybindings and contexts"),
    RegisteredCommand::hidden("/keybindings", "Alias for /keys"),
    RegisteredCommand::public("/diff", "Cycle or set diff display mode (off/inline/full/pinned/file)"),
    RegisteredCommand::public("/update", "Check for pi-gui updates"),
    RegisteredCommand::public("/restart", "Restart with current binary"),
    RegisteredCommand::public("/resume", "Open session picker"),
    RegisteredCommand::public("/sessions", "Alias for /resume"),
    RegisteredCommand::public("/session", "Alias for /resume"),
    RegisteredCommand::public("/save", "Bookmark session for easy access"),
    RegisteredCommand::public("/unsave", "Remove bookmark from session"),
    RegisteredCommand::public("/rename", "Rename current session"),
    RegisteredCommand::public("/fork", "Fork session into a new window (optional prompt)"),
    RegisteredCommand::hidden("/split", "Alias for /fork"),
    RegisteredCommand::public("/quit", "Exit pi-gui"),
];

/// Every non-hidden slash command with its one-line description, in
/// registration order. The `/help` overlay uses this to list commands its
/// hand-written sections have not covered, so a newly registered command can
/// never be invisible to users.
pub(crate) fn registered_command_entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    REGISTERED_COMMANDS
        .iter()
        .filter(|command| !command.hidden)
        .map(|command| (command.name, crate::i18n::tr(command.help)))
}

pub(crate) fn registered_command(name: &str) -> Option<RegisteredCommand> {
    REGISTERED_COMMANDS
        .iter()
        .copied()
        .find(|command| command.name == name)
}

pub(crate) fn help_markdown() -> String {
    let mut help = format!("{}\n\n", crate::i18n::tr("**Commands**"));
    for (name, description) in registered_command_entries() {
        help.push_str(&format!("- `{name}` — {description}\n"));
    }
    help
}

/// Commands that open the session browser instead of reaching the runtime.
pub(crate) fn is_resume_command(content: &str) -> bool {
    matches!(content.trim(), "/resume" | "/sessions" | "/session")
}

/// Both account aliases open Desktop's native picker, not a runtime prompt.
pub(crate) fn is_accounts_command(content: &str) -> bool {
    matches!(content.trim(), "/account" | "/accounts")
}

/// Target of a `/reset` command typed in the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResetCommand {
    /// Bare `/reset`: the provider of the panel's current session.
    Current,
    OpenAi,
    Claude,
}

/// Parse `/reset`, `/reset <provider>` and the TUI spelling
/// `/reset usage limits <provider>`. Desktop always opens the read-only
/// review dialog, so the TUI's `confirm` and `cancel` suffixes are accepted
/// and only ever open that review. Nothing is spent without the dialog's button.
pub(crate) fn reset_command(content: &str) -> Option<ResetCommand> {
    let words: Vec<&str> = content.split_whitespace().collect();
    let rest = match words.as_slice() {
        ["/reset", "usage", "limits", rest @ ..] if !rest.is_empty() => rest,
        ["/reset", "usage", ..] => return None,
        ["/reset", rest @ ..] => rest,
        _ => return None,
    };
    let (provider, suffix) = match rest {
        [] => return Some(ResetCommand::Current),
        [provider] => (*provider, None),
        [provider, suffix] => (*provider, Some(*suffix)),
        _ => return None,
    };
    if !matches!(suffix, None | Some("confirm" | "cancel")) {
        return None;
    }
    match provider.to_ascii_lowercase().as_str() {
        "openai" | "codex" | "chatgpt" => Some(ResetCommand::OpenAi),
        "claude" | "anthropic" => Some(ResetCommand::Claude),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_command_accepts_desktop_and_tui_spellings() {
        assert_eq!(reset_command("/reset"), Some(ResetCommand::Current));
        assert_eq!(reset_command(" /reset claude "), Some(ResetCommand::Claude));
        assert_eq!(
            reset_command("/reset Anthropic"),
            Some(ResetCommand::Claude)
        );
        assert_eq!(
            reset_command("/reset usage limits claude"),
            Some(ResetCommand::Claude)
        );
        assert_eq!(
            reset_command("/reset usage limits claude confirm"),
            Some(ResetCommand::Claude)
        );
        assert_eq!(
            reset_command("/reset usage limits openai"),
            Some(ResetCommand::OpenAi)
        );
        assert_eq!(reset_command("/reset codex"), Some(ResetCommand::OpenAi));
        for other in [
            "/resetting",
            "/reset gemini",
            "/reset claude now",
            "/reset usage limits",
            "/reset usage",
            "reset claude",
        ] {
            assert_eq!(reset_command(other), None, "{other}");
        }
    }

    #[test]
    fn account_aliases_match_complete_commands_only() {
        for command in ["/account", "/accounts", "  /accounts\n", "\t/account "] {
            assert!(is_accounts_command(command));
        }
        for command in ["/accounting", "/accounts-extra", "/account foo", "account"] {
            assert!(!is_accounts_command(command));
        }
    }

    #[test]
    fn desktop_catalog_contains_the_full_tui_command_surface() {
        assert!(REGISTERED_COMMANDS.len() >= 30);
        for command in [
            "/help", "/model", "/agents", "/commit", "/effort", "/clear", "/rewind", "/compact",
            "/test", "/resume", "/rename", "/quit",
        ] {
            assert!(registered_command(command).is_some(), "missing {command}");
        }
        assert!(!registered_command_entries().any(|(name, _)| name == "/zzz"));
    }
}
