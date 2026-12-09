//! AI actions: ask a model about a folder, smart rename and natural-language
//! search.
//!
//! The model only ever *proposes* something (an answer, a plan of moves or
//! renames, a search filter) as JSON matching a schema. Rusty validates that
//! proposal, shows a preview and performs any file operation itself, so every
//! provider behaves the same and none of them gets to touch the disk.
//!
//! Providers sit behind the small [`Provider`] trait. Today there is one
//! kind, [`cli::CliProvider`], which runs the AI command-line tool the user
//! already has (Claude Code, OpenCode, Codex or Gemini CLI). An HTTP provider
//! (Ollama / OpenAI-compatible / Anthropic API) plugs in as another
//! [`ProviderKind`] without changing the actions.
//!
//! Everything here is plain data or blocking work meant for worker threads.

pub mod cli;
pub mod context;
pub mod embed;
pub mod placement;
pub mod plan;
pub mod search;
pub mod words;

use crate::settings::AiSettings;
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// Something that can answer a prompt with JSON matching a schema.
/// Implementations block, so call them from `gio::spawn_blocking`.
pub trait Provider: Send {
    /// Short name for banners, e.g. "OpenCode (deepseek/deepseek-chat)".
    fn label(&self) -> String;
    /// Ask once. `schema` is a JSON Schema the reply must match; providers
    /// that can't enforce it put it in the prompt, and Rusty checks the
    /// reply either way.
    /// Setting `stop` ends a running request early (with an error).
    fn ask(&self, prompt: &str, schema: &Value, stop: &AtomicBool) -> Result<Value, String>;
}

/// The kinds of provider the settings can name, as `"<kind>:<id>"`.
/// `"auto"` picks the first installed CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    Cli(cli::Cli),
    // Api(api::Api)  -- the HTTP backend (Ollama / OpenAI-compatible / Anthropic) goes here.
}

impl ProviderKind {
    pub fn id(&self) -> String {
        match self {
            ProviderKind::Cli(c) => format!("cli:{}", c.id()),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let (kind, name) = id.split_once(':')?;
        match kind {
            "cli" => cli::Cli::from_id(name).map(ProviderKind::Cli),
            _ => None,
        }
    }
}

/// The provider the settings ask for, ready to use, or why there's none.
/// Looks for programs on disk, so call it off the UI thread.
pub fn provider_from(settings: &AiSettings) -> Result<Box<dyn Provider>, String> {
    let kind = if settings.provider == "auto" {
        cli::Cli::ALL
            .into_iter()
            .find(|c| c.find().is_some())
            .map(ProviderKind::Cli)
            .ok_or_else(|| {
                "No AI tool found. Install Claude Code, OpenCode, Codex or Gemini CLI, \
                 then pick it in AI Settings."
                    .to_string()
            })?
    } else {
        ProviderKind::from_id(&settings.provider)
            .ok_or_else(|| format!("Unknown AI provider “{}”. Pick one in AI Settings.", settings.provider))?
    };
    let model = settings.models.get(&kind.id()).cloned().unwrap_or_default();
    match kind {
        ProviderKind::Cli(c) => {
            let program = c
                .find()
                .ok_or_else(|| format!("{} isn't installed (couldn't find “{}”).", c.label(), c.id()))?;
            Ok(Box::new(cli::CliProvider { cli: c, program, model }))
        }
    }
}

/// Ask and turn the reply into `T`, with a readable error if it doesn't fit.
pub fn ask_typed<T: serde::de::DeserializeOwned>(p: &dyn Provider, prompt: &str, schema: &Value, stop: &AtomicBool) -> Result<T, String> {
    let v = p.ask(prompt, schema, stop)?;
    serde_json::from_value(v).map_err(|e| format!("{} replied in an unexpected shape ({e}). Try again.", p.label()))
}

/// Pull the JSON object out of a model's text reply: tolerates code fences
/// and chatter around it.
pub fn extract_json(text: &str) -> Option<Value> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        if v.is_object() {
            return Some(v);
        }
        // Some CLIs wrap the reply as a JSON string.
        if let Some(s) = v.as_str() {
            return extract_json(s);
        }
    }
    // Try every '{' as a start; the first complete object wins.
    for (i, _) in t.match_indices('{') {
        let mut de = serde_json::Deserializer::from_str(&t[i..]).into_iter::<Value>();
        if let Some(Ok(v)) = de.next() {
            if v.is_object() {
                return Some(v);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_chatter() {
        let v = extract_json("Sure!\n```json\n{\"a\": [1, {\"b\": \"}\"}]}\n```\nDone.").unwrap();
        assert_eq!(v["a"][1]["b"], "}");
        assert_eq!(extract_json("{\"x\":1}").unwrap()["x"], 1);
        assert_eq!(extract_json("\"{\\\"x\\\":2}\"").unwrap()["x"], 2);
        assert!(extract_json("no json here").is_none());
    }

    #[test]
    fn provider_ids_roundtrip() {
        for c in cli::Cli::ALL {
            let k = ProviderKind::Cli(c);
            assert_eq!(ProviderKind::from_id(&k.id()), Some(k));
        }
        assert_eq!(ProviderKind::from_id("cli:nope"), None);
        assert_eq!(ProviderKind::from_id("auto"), None);
    }
}
