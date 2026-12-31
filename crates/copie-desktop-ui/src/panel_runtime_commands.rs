//! Runtime slash commands execute on the selected session's own connection.
use super::*;
use jcode_sdk::api::RuntimeCommand;

fn parse_runtime_command(_content: &str) -> Option<(RuntimeCommand, Vec<String>)> {
    // pi has no Jcode runtime commands (auth, subscription, swarm, ...).
    None
}

impl Panel {
    pub(super) fn handle_runtime_command(&mut self, content: &str, cx: &mut Context<Self>) -> bool {
        let Some((command, args)) = parse_runtime_command(content) else {
            return false;
        };
        if self.is_side_document() || self.preview_state.is_some() {
            self.items.push(Item::Error(
                crate::i18n::tr("Runtime commands require a live session.").into(),
            ));
        } else {
            self.bridge.send(Command::RuntimeCommand {
                session_id: self.session_id.clone(),
                command,
                args,
            });
        }
        cx.notify();
        true
    }
}
