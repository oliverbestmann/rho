//! The session's slash commands: rho's own (`/compact`, `/fork`, `/usage`,
//! `/redact`, `/sessions:list`, the tag commands) and the extensions'.

use anyhow::{Context as _, Result, bail};

use crate::engine::compact::summary_of;
use crate::engine::extension::{CommandName, SlashCommand};

use crate::provider::{Content, Message, NoteType};

use super::{Agent, Session};

impl Agent {
    /// The session's slash commands: rho's own, then the extensions'.
    pub fn commands(&self, session: &Session) -> Vec<SlashCommand> {
        let own = [
            (
                "compact",
                "Summarize the conversation to free up context",
                Some("optional focus for the summary"),
            ),
            (
                "fork",
                "Copy this session into a new one that goes on from here",
                None,
            ),
            (
                "usage",
                "Show token, cache and cost usage of this session",
                None,
            ),
            (
                "redact",
                "Mask a phrase in all saved sessions, the history index and memories",
                Some("exact phrase"),
            ),
            (
                "sessions:list",
                "List the sessions used last, with their ids",
                None,
            ),
            (
                "tag:add",
                "Tag this session",
                Some("tags, separated by spaces"),
            ),
            (
                "tag:remove",
                "Remove tags from this session",
                Some("tags, separated by spaces"),
            ),
            ("tags:list", "Show this session's tags", None),
        ];
        let own = own.map(|(name, description, hint)| SlashCommand {
            name: CommandName::from_static(name),
            description: description.into(),
            hint: hint.map(Into::into),
        });
        own.into_iter()
            .chain(session.commands.iter().cloned())
            .collect()
    }

    /// Runs `/name args`, one of `commands`. `None` if there is no such
    /// command: the text is a prompt for the model then.
    pub async fn slash_command(
        &self,
        session: &mut Session,
        name: &str,
        args: &str,
    ) -> Option<Result<()>> {
        let result = match name {
            "compact" => self.compact(session, args).await,
            "fork" => fork(session).await,
            "sessions:list" => list(session).await,
            "tag:add" | "tag:remove" => change_tags(session, name == "tag:add", args).await,
            "tags:list" => tag_list(session)
                .await
                .map(|text| reply(session, "/tags:list", &text)),
            "redact" => self.redact(session, args).await,
            "usage" => {
                let report = session.usage_report();
                reply(session, "/usage", &report);
                Ok(())
            }
            _ if session.commands.iter().any(|c| c.name.as_str() == name) => {
                self.command(session, &CommandName::new(name), args).await;
                Ok(())
            }
            _ => return None,
        };
        // Saves the reply, and `Context::set_stored` values a command changed.
        session.save().await;
        Some(result)
    }

    /// Runs an extension's slash command and shows its reply, after the
    /// clear it may have requested, so the reply starts the new epoch.
    async fn command(&self, session: &mut Session, name: &CommandName, args: &str) {
        for ext in &self.extensions {
            if let Some(text) = ext.command(&session.ctx, name, args).await {
                if session.ctx.take_clear() {
                    self.clear(session).await;
                }
                let title = format!("/{name} {args}");
                reply(session, title.trim_end(), &text);
                return;
            }
        }
    }

    /// `/redact <phrase>`: replaces `phrase` with `store::MASK` in the
    /// session's history, in every stored session and, through the
    /// extensions' `redact` hooks, in their stores. Shows a summary.
    pub async fn redact(&self, session: &mut Session, phrase: &str) -> Result<()> {
        if phrase.is_empty() {
            bail!("usage: /redact <phrase>");
        }
        for m in &mut session.history {
            if crate::store::redact_content(&mut m.content, phrase) {
                // The prompt cache no longer matches.
                session.last_request = None;
            }
        }
        if let Some(title) = session.ctx.title().filter(|t| t.contains(phrase)) {
            session
                .ctx
                .restore_title(Some(title.replace(phrase, crate::store::MASK)));
        }
        session.ctx.redact_stored(phrase);
        let mut lines = vec![];
        if let Some(p) = &session.persist {
            let (messages, sessions) = p.store.redact(phrase).await?;
            lines.push(format!(
                "- Sessions: {messages} messages in {sessions} sessions"
            ));
        }
        for ext in &self.extensions {
            if let Some(reply) = ext.redact(&session.ctx, phrase).await {
                lines.push(format!("- {reply}"));
            }
        }
        // Not the phrase: the note is saved.
        reply(session, "/redact", &lines.join("\n"));
        Ok(())
    }
}

/// `/fork`: copies the saved session under a new id, titled "fork of ...".
/// The reply, with a link for the web client, is only in this session; the
/// fork tells the model to retitle it with the next prompt. If nothing was
/// said since a compaction, the fork ends before it (ADR 0098).
async fn fork(session: &mut Session) -> Result<()> {
    session.try_save().await?;
    let store = &session
        .persist
        .as_ref()
        .context("sessions are not saved")?
        .store;
    let from = session.ctx.session_id();
    let original = session.ctx.title().unwrap_or_else(|| from.to_string());
    let title = format!("fork of {original}");
    let id = crate::store::SessionId::generate();
    // Sent with the user's next message: it merges into this one.
    let note = Content::system_note(format!(
        "This session is a fork of \"{original}\". Once the user's message shows where this fork is going, give the session a new title that fits it."
    ));
    let before = only_summary(&session.history).then_some(i64::MAX);
    store.fork(from, &id, &title, vec![note], before).await?;
    // The web client's route; links in notes open in a new tab.
    let text = title.replace('[', "\\[").replace(']', "\\]");
    reply(
        session,
        "/fork",
        &format!("Forked into [{text}](/session/{id})."),
    );
    Ok(())
}

/// Whether the history is a compaction summary without a prompt or an answer after it.
fn only_summary(history: &[Message]) -> bool {
    let [first] = history else { return false };
    let mut said = first
        .content
        .iter()
        .filter(|c| matches!(c, Content::Text { .. } | Content::Image { .. }));
    matches!(said.next(), Some(Content::Text { text }) if summary_of(text).is_some())
        && said.next().is_none()
}

/// How many sessions `/sessions:list` shows.
const LISTED: usize = 10;

/// `/sessions:list`: the sessions updated last, but not this one and no
/// aliases (ADR 0065), with id, title and cwd.
async fn list(session: &Session) -> Result<()> {
    let store = session.ctx.store().context("sessions are not saved")?;
    // shortcut: fewer than LISTED if most of the newest are aliases; page on if that happens.
    let page = store.list(None, None, 5 * LISTED).await?;
    let this = session.ctx.session_id();
    let lines: Vec<_> = page
        .sessions
        .iter()
        .filter(|s| s.alias_of.is_none() && s.id != *this)
        .take(LISTED)
        .map(|s| {
            let title = s.title.as_deref().unwrap_or("(untitled)");
            format!("- `{}` {title} (`{}`)", s.id, s.cwd.display())
        })
        .collect();
    let text = if lines.is_empty() {
        "No other sessions.".to_string()
    } else {
        lines.join("\n")
    };
    reply(session, "/sessions:list", &text);
    Ok(())
}

/// `/tag:add` and `/tag:remove` (ADR 0083). Derived tags (`project:`,
/// `api`, `user:`, `preset:`) cannot be changed here.
async fn change_tags(session: &mut Session, add: bool, args: &str) -> Result<()> {
    let names: Vec<&str> = args.split_whitespace().collect();
    if names.is_empty() {
        bail!("usage: /tag:{} <tags>", if add { "add" } else { "remove" });
    }
    // The tag rows need the session row.
    session.try_save().await?;
    let store = session.ctx.store().context("sessions are not saved")?;
    let id = session.ctx.session_id();
    let mut own = store
        .tags(std::slice::from_ref(id))
        .await?
        .remove(id)
        .unwrap_or_default();
    for name in names {
        if name.starts_with("project:") {
            bail!("{name} comes from the session's project; change it with /project.");
        }
        if crate::store::derived_tag(name) {
            bail!("{name} marks a session of the API; it cannot be changed.");
        }
        if add {
            if !valid_tag(name) {
                bail!(
                    "{name}: a tag has letters, digits, `.`, `_`, `-` and `:`, starts with a letter or digit, at most 64."
                );
            }
            if !own.iter().any(|t| t == name) {
                own.push(name.into());
            }
        } else {
            let before = own.len();
            own.retain(|t| t != name);
            if own.len() == before {
                bail!("This session has no tag {name}.");
            }
        }
    }
    store.set_tags(id, own).await?;
    let title = if add { "/tag:add" } else { "/tag:remove" };
    let text = tag_list(session).await?;
    reply(session, title, &text);
    Ok(())
}

pub(crate) fn valid_tag(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c))
}

async fn tag_list(session: &Session) -> Result<String> {
    let own = match session.ctx.store() {
        Some(store) => {
            let id = session.ctx.session_id();
            store
                .tags(std::slice::from_ref(id))
                .await?
                .remove(id)
                .unwrap_or_default()
        }
        None => Vec::new(),
    };
    let tags = crate::store::tags(own, session.ctx.project().as_deref());
    Ok(if tags.is_empty() {
        "No tags.".into()
    } else {
        format!("Tags: {}", tags.join(", "))
    })
}

/// Shows a command's reply as a text note, saved with the session.
fn reply(session: &Session, title: &str, text: &str) {
    session.ctx.notify(NoteType::Text, title, text, false);
}
