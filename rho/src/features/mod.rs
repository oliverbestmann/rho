//! rho's features beyond the core loop and tools, each an `Extension`. The
//! order of `extensions` is the hook order.

pub(crate) mod api;
pub(crate) mod ask_user;
pub(crate) mod background_task;
pub(crate) mod clear;
pub(crate) mod context_notice;
pub(crate) mod discard;
pub(crate) mod fetch_url;
pub(crate) mod git_gate;
pub(crate) mod go_check;
pub(crate) mod go_doc;
pub(crate) mod history;
pub(crate) mod image_gen;
pub(crate) mod index;
pub(crate) mod mcp;
pub(crate) mod memory;
pub(crate) mod plan;
pub(crate) mod ponytail;
pub(crate) mod project;
pub(crate) mod project_context;
pub(crate) mod review;
pub(crate) mod ripgrep_find;
pub(crate) mod secrets;
pub(crate) mod session_message;
pub(crate) mod session_title;
pub(crate) mod skills;
pub(crate) mod web_search;

use std::sync::Arc;

use crate::engine::extension::DynExtension;

/// The built-in tools and every feature, in hook order.
pub fn extensions() -> Vec<Arc<dyn DynExtension>> {
    let secrets = secrets::Secrets::new();
    let restore = api::preset::Restore {
        config_dir: crate::config_dir(),
    };
    [
        // First, so every hook sees the preset of a resumed API session.
        vec![Arc::new(restore) as Arc<dyn DynExtension>],
        crate::builtin(),
        vec![
            Arc::new(crate::engine::sandbox::GrantCommands),
            Arc::new(git_gate::GitGate),
            Arc::new(go_check::GoCheck::default()),
            Arc::new(ripgrep_find::RipgrepFind),
            Arc::new(go_doc::GoDoc),
            Arc::new(fetch_url::FetchUrl),
            Arc::new(web_search::WebSearch),
            Arc::new(image_gen::ImageGen::from_config()),
            Arc::new(mcp::Mcp::default()),
            Arc::new(memory::Memory::default()),
            Arc::new(history::History::default()),
            Arc::new(session_title::SessionTitle),
            Arc::new(session_message::SessionMessage),
            Arc::new(background_task::BackgroundTasks),
            Arc::new(context_notice::ContextNotice),
            Arc::new(discard::Discards),
            Arc::new(clear::Clear),
            Arc::new(ask_user::AskUser),
            Arc::new(plan::Plans),
            Arc::new(review::Review),
            Arc::new(project::Projects),
            Arc::new(ponytail::Ponytail),
            // After every extension that adds profiles or features, and
            // before `Skills`, which lists the skills of the features on.
            Arc::new(api::preset::Lock),
            Arc::new(skills::Skills::from_config()),
            // After every extension that adds features, so all are listed.
            Arc::new(crate::engine::feature::FeatureCommands),
            // Last, so the project instructions end the system prompt.
            Arc::new(project_context::ProjectContext::default()),
            // After every extension that changes prompts or tool output.
            Arc::new(secrets),
        ],
    ]
    .concat()
}
