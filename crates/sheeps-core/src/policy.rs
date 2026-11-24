//! Policy Engine placeholder — "permissão antes de autonomia; negar por
//! padrão" (princípio 3 do README; docs/architecture/target.md §5.3).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Ações sensíveis do domínio que nunca devem ser automáticas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Send,
    Merge,
    Deploy,
    Publish,
    Delete,
}

/// Decisão de política sobre uma ação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Deny,
    NeedsApproval,
}

/// Placeholder do Policy Engine: enquanto não existe política real, toda
/// ação sensível exige aprovação humana.
pub fn decide(_action: Action) -> Decision {
    Decision::NeedsApproval
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toda_acao_sensivel_exige_aprovacao_no_placeholder() {
        for action in [
            Action::Send,
            Action::Merge,
            Action::Deploy,
            Action::Publish,
            Action::Delete,
        ] {
            assert_eq!(decide(action), Decision::NeedsApproval);
        }
    }
}
