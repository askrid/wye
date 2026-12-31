//! Upgrade checks: which fields of a request a target model would reject.
//!
//! Moving an alias or a client to a newer model fails in production when the
//! newer model refuses what the older one accepted. [`UpgradeScanner`] reads
//! the few request fields the rules name, with constant memory, and
//! [`Target::issues`] lists the rules that a model breaks. Report only: the
//! request is never changed.
//!
//! Only a model of the table can be a [`Target`], so that "nothing found"
//! never means "never looked".

mod scanner;

use std::fmt;

pub use scanner::UpgradeScanner;

/// A section of Anthropic's documentation.
macro_rules! docs {
    ($page:literal) => {
        concat!("https://platform.claude.com/docs/en/", $page)
    };
}

/// What a request uses that some models reject.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Findings {
    /// `thinking.type`.
    pub thinking: Option<Thinking>,
    /// `tool_choice.type` is `any` or `tool`.
    pub forced_tool_choice: bool,
    /// A `tools[].type` of an earlier computer-use tool.
    pub computer_tool: bool,
    /// The last `messages[]` entry is an assistant turn (prefill).
    pub prefill: bool,
    /// A `messages[]` entry with role `system`.
    pub system_role: bool,
    /// `temperature`, `top_p`, or `top_k` is set.
    pub sampling: bool,
}

/// A request's `thinking.type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thinking {
    /// `disabled`.
    Disabled,
    /// `between_tools`, which only Sonnet 5.5 has.
    BetweenTools,
    /// Manual extended thinking with `budget_tokens`.
    Enabled,
    /// Any other type, such as `adaptive`.
    Other,
}

/// A request change a newer model requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// `thinking.type` is `disabled`.
    ThinkingDisabled,
    /// `thinking.type` is `between_tools`.
    BetweenTools,
    /// Manual thinking with `budget_tokens`.
    BudgetTokens,
    /// `tool_choice.type` is `any` or `tool`.
    ForcedToolChoice,
    /// An earlier computer-use tool type.
    ComputerTool,
    /// The last message is an assistant turn.
    Prefill,
    /// `temperature`, `top_p`, or `top_k` is set.
    Sampling,
    /// A message with role `system`.
    SystemRole,
}

/// What each model family always rejects, by the pages [`Rule::source`] names,
/// read on 2026-12-31. A new model gets its name here.
///
/// Three things depend on more than the fields read here. Opus 5 and Haiku
/// 5.5 reject disabled thinking only at effort `xhigh` and `max`, which is left
/// out. Bedrock takes `computer_20251124` where Anthropic's API doesn't. With
/// API version `2023-06-01`, a `temperature` of 1 or a `top_p` of 0.99 passes.
const MODELS: [(&[&str], &[Rule]); 8] = {
    use Rule::*;
    [
        (
            &[
                "claude-opus-5-6",
                "claude-sonnet-5-6",
                "claude-fable-5-2",
                "claude-mythos-5-2",
                "claude-opus-5-5",
            ],
            &[
                ThinkingDisabled,
                BetweenTools,
                BudgetTokens,
                ForcedToolChoice,
                ComputerTool,
                Prefill,
                Sampling,
            ],
        ),
        (
            &["claude-sonnet-5-5"],
            &[
                ThinkingDisabled,
                BudgetTokens,
                ForcedToolChoice,
                ComputerTool,
                Prefill,
                Sampling,
            ],
        ),
        (
            &["claude-haiku-5-5"],
            &[BetweenTools, BudgetTokens, ComputerTool, Prefill, Sampling],
        ),
        (
            &["claude-fable-5-1", "claude-mythos-5-1"],
            &[
                ThinkingDisabled,
                BetweenTools,
                BudgetTokens,
                ForcedToolChoice,
                Prefill,
                Sampling,
            ],
        ),
        (
            &["claude-fable-5", "claude-mythos-5"],
            &[
                ThinkingDisabled,
                BetweenTools,
                BudgetTokens,
                Prefill,
                Sampling,
            ],
        ),
        (
            &["claude-opus-5", "claude-opus-4-8"],
            &[BetweenTools, BudgetTokens, Prefill, Sampling],
        ),
        (
            &["claude-sonnet-5", "claude-opus-4-7"],
            &[BetweenTools, BudgetTokens, Prefill, Sampling, SystemRole],
        ),
        (
            &["claude-opus-4-6", "claude-sonnet-4-6"],
            &[BetweenTools, Prefill, SystemRole],
        ),
    ]
};

impl Rule {
    /// The name in usage records and telemetry.
    pub fn name(self) -> &'static str {
        match self {
            Self::ThinkingDisabled => "thinking_disabled",
            Self::BetweenTools => "between_tools",
            Self::BudgetTokens => "budget_tokens",
            Self::ForcedToolChoice => "forced_tool_choice",
            Self::ComputerTool => "computer_tool",
            Self::Prefill => "prefill",
            Self::Sampling => "sampling",
            Self::SystemRole => "system_role",
        }
    }

    /// What the client changes, for `wye explain`.
    pub fn fix(self) -> &'static str {
        match self {
            Self::ThinkingDisabled => "thinking cannot be disabled; omit thinking or use effort",
            Self::BetweenTools => {
                "thinking type between_tools is rejected; omit thinking or use effort"
            }
            Self::BudgetTokens => {
                "manual thinking budgets are rejected; use adaptive thinking and effort"
            }
            Self::ForcedToolChoice => {
                "tool_choice any or tool is rejected; use auto with strict tools"
            }
            Self::ComputerTool => {
                "earlier computer-use tool types are rejected; use the current toolset"
            }
            Self::Prefill => {
                "a prefilled assistant turn is rejected; end messages with a user turn"
            }
            Self::Sampling => {
                "temperature, top_p, and top_k are rejected, some defaults aside; omit them"
            }
            Self::SystemRole => "role system in messages is rejected; use the system field",
        }
    }

    /// Where the provider says so, and for which models.
    pub fn source(self) -> &'static str {
        match self {
            Self::ThinkingDisabled | Self::BetweenTools | Self::BudgetTokens => {
                docs!("build-with-claude/thinking/reference/configuration#thinking-types-by-model")
            }
            Self::ForcedToolChoice => {
                docs!("agents-and-tools/tool-use/define-tools#forcing-tool-use")
            }
            Self::ComputerTool => {
                docs!("agents-and-tools/tool-use/computer-use-tool#earlier-tool-versions")
            }
            Self::Prefill => {
                docs!("build-with-claude/working-with-messages#putting-words-in-claudes-mouth")
            }
            Self::Sampling => {
                docs!("build-with-claude/thinking/reference/configuration#sampling-parameters")
            }
            Self::SystemRole => {
                docs!("build-with-claude/mid-conversation-system-messages#feature-availability")
            }
        }
    }

    fn applies(self, f: &Findings) -> bool {
        match self {
            Self::ThinkingDisabled => f.thinking == Some(Thinking::Disabled),
            Self::BetweenTools => f.thinking == Some(Thinking::BetweenTools),
            Self::BudgetTokens => f.thinking == Some(Thinking::Enabled),
            Self::ForcedToolChoice => f.forced_tool_choice,
            Self::ComputerTool => f.computer_tool,
            Self::Prefill => f.prefill,
            Self::Sampling => f.sampling,
            Self::SystemRole => f.system_role,
        }
    }
}

/// A model that requests are checked against.
#[derive(Debug, Clone)]
pub struct Target {
    name: Box<str>,
    rules: &'static [Rule],
}

impl Target {
    /// `model` is a family of the table or a dated id of it
    /// (`claude-opus-5-5-20261001`), or it is refused.
    pub fn new(model: &str) -> Result<Self, NoRules> {
        MODELS
            .into_iter()
            .find(|(families, _)| families.iter().any(|family| in_family(model, family)))
            .map(|(_, rules)| Self {
                name: model.into(),
                rules,
            })
            .ok_or_else(|| NoRules(model.into()))
    }

    /// The model's name, as it was given.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The rules that a request with `findings` breaks.
    pub fn issues(&self, findings: Findings) -> impl Iterator<Item = Rule> {
        self.rules
            .iter()
            .copied()
            .filter(move |rule| rule.applies(&findings))
    }
}

/// A model that Wye has no rules for. [`fmt::Display`] says which it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRules(Box<str>);

impl fmt::Display for NoRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known: Vec<&str> = MODELS
            .iter()
            .flat_map(|(names, _)| *names)
            .copied()
            .collect();
        write!(
            f,
            "there are no rules for {:?}, only for {}",
            self.0,
            known.join(", ")
        )
    }
}

/// Whether `model` is `family` or a dated id of it (`family-20261001`), so
/// `claude-opus-5` does not match `claude-opus-5-5`.
fn in_family(model: &str, family: &str) -> bool {
    match model.strip_prefix(family) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix('-')
            .is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

#[cfg(test)]
mod tests;
