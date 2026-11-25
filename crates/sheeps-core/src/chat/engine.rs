//! Modelo puro da fila, usado por testes de propriedade e pela checagem de
//! consistência. O store persiste as mesmas transições; este modelo prova as
//! regras sem banco, sem terminal e sem relógio real.
//!
//! Invariantes exercitados: I1 (um item por mensagem aceita), I3 (um item em
//! voo), I4 (`acked` com evidência), I5 (estado terminal nunca é despachado),
//! I6 (sequência), I8 (sem retry automático).

use crate::chat::queue::{AckEvidence, AckKind, QueueState, QueueViolation, may_transition};
use crate::time::Timestamp;

/// Item do modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelItem {
    /// Identidade local do modelo.
    pub id: u64,
    /// Estado atual.
    pub state: QueueState,
    /// Tentativas de escrita.
    pub attempts: u32,
    /// Nonce da tentativa em voo.
    pub nonce: Option<String>,
    /// Evidência de entrega.
    pub evidence: Option<AckEvidence>,
    /// Item reenviado por decisão humana.
    pub retry_of: Option<u64>,
}

/// Operações que o modelo aceita. A propriedade gera sequências arbitrárias.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueOp {
    /// Mensagem aceita pelo humano.
    Submit,
    /// Dispatcher reivindica o primeiro item.
    Claim,
    /// Escrita aceita com início observado.
    WriteAccepted,
    /// Escrita com resultado ambíguo.
    WriteAmbiguous,
    /// Escrita rejeitada antes da aceitação.
    WriteRejected,
    /// Confirmação com nonce correto.
    Ack,
    /// Confirmação com nonce errado; deve ser ignorada.
    AckBadNonce,
    /// Prazo vencido.
    Timeout,
    /// Humano cancela.
    Cancel,
    /// Adaptador confirma cancelamento.
    CancelConfirm,
    /// Coordenador morre.
    Crash,
    /// Coordenador reinicia e reconcilia.
    Reconcile,
    /// Humano marca um item `unknown` como entregue.
    HumanMarkDelivered,
    /// Humano reenvia um item `unknown` ou `failed`.
    Resend,
    /// Política mudou; não altera a fila.
    PolicyChange,
}

/// Estado do modelo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueModel {
    items: Vec<ModelItem>,
    accepted: u32,
    writes: u32,
    next_id: u64,
    nonce_seq: u64,
    dispatched_after_block: bool,
    human_decisions: u32,
}

/// Erro de operação no modelo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    /// Operação não se aplica ao estado atual.
    NotApplicable,
    /// Transição proibida.
    InvalidTransition,
    /// Não existe item para a operação.
    NoItem,
    /// Item em estado que não permite reenvio.
    NotResendable,
}

impl QueueModel {
    /// Cria um modelo vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Itens, em ordem de criação.
    pub fn items(&self) -> &[ModelItem] {
        &self.items
    }

    /// Mensagens aceitas.
    pub const fn accepted_messages(&self) -> u32 {
        self.accepted
    }

    /// Escritas efetivamente tentadas no adaptador.
    pub const fn adapter_writes(&self) -> u32 {
        self.writes
    }

    fn in_flight(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.state.in_flight())
            .count()
    }

    fn next_nonce(&mut self) -> String {
        self.nonce_seq += 1;
        format!("n_{:04}", self.nonce_seq)
    }

    /// Aplica uma operação e valida a máquina antes de aceitar o resultado.
    pub fn apply(&mut self, op: QueueOp) -> Result<(), ModelError> {
        let snapshot = self.clone();
        let result = self.apply_inner(op);
        if result.is_err() {
            *self = snapshot;
        }
        result
    }

    fn apply_inner(&mut self, op: QueueOp) -> Result<(), ModelError> {
        match op {
            QueueOp::Submit => {
                let id = self.next_id;
                self.next_id += 1;
                self.items.push(ModelItem {
                    id,
                    state: QueueState::Queued,
                    attempts: 0,
                    nonce: None,
                    evidence: None,
                    retry_of: None,
                });
                self.accepted += 1;
                Ok(())
            }
            QueueOp::Claim => {
                if self.in_flight() > 0 {
                    return Err(ModelError::NotApplicable);
                }
                let nonce = self.next_nonce();
                let item = self
                    .items
                    .iter_mut()
                    .find(|item| item.state == QueueState::Queued)
                    .ok_or(ModelError::NoItem)?;
                if item.state.is_blocked_for_dispatch()
                    || !may_transition(item.state, QueueState::Dispatching)
                {
                    self.dispatched_after_block = true;
                    return Err(ModelError::InvalidTransition);
                }
                item.state = QueueState::Dispatching;
                item.attempts += 1;
                item.nonce = Some(nonce);
                Ok(())
            }
            QueueOp::WriteAccepted => {
                let item = self.first_in_flight()?;
                if item.state != QueueState::Dispatching {
                    return Err(ModelError::NotApplicable);
                }
                self.writes += 1;
                let evidence = self.evidence(AckKind::TurnStarted);
                let item = self.first_in_flight()?;
                item.state = QueueState::Dispatched;
                item.evidence = Some(evidence);
                Ok(())
            }
            QueueOp::WriteAmbiguous => {
                let item = self.first_in_flight()?;
                if item.state != QueueState::Dispatching {
                    return Err(ModelError::NotApplicable);
                }
                self.writes += 1;
                let item = self.first_in_flight()?;
                item.state = QueueState::Unknown;
                Ok(())
            }
            QueueOp::WriteRejected => {
                let item = self.first_in_flight()?;
                if item.state != QueueState::Dispatching {
                    return Err(ModelError::NotApplicable);
                }
                self.writes += 1;
                let item = self.first_in_flight()?;
                item.state = QueueState::Failed;
                Ok(())
            }
            QueueOp::Ack => {
                let Some(index) = self
                    .items
                    .iter()
                    .position(|item| item.state == QueueState::Dispatched)
                else {
                    return Err(ModelError::NoItem);
                };
                if self.items[index].evidence.is_none() {
                    return Err(ModelError::InvalidTransition);
                }
                self.items[index].state = QueueState::Acked;
                Ok(())
            }
            QueueOp::AckBadNonce => {
                let Some(index) = self
                    .items
                    .iter()
                    .position(|item| item.state == QueueState::Dispatched)
                else {
                    return Err(ModelError::NoItem);
                };
                let expected = self.items[index].nonce.clone();
                let observed = self.next_nonce();
                if observed == expected.unwrap_or_default() {
                    return Err(ModelError::InvalidTransition);
                }
                // Um nonce errado não muda o estado nem apaga a evidência.
                Ok(())
            }
            QueueOp::Timeout => {
                let Some(index) = self
                    .items
                    .iter()
                    .position(|item| item.state == QueueState::Dispatched)
                else {
                    return Err(ModelError::NoItem);
                };
                self.items[index].state = QueueState::Unknown;
                Ok(())
            }
            QueueOp::Cancel => {
                if let Some(item) = self
                    .items
                    .iter_mut()
                    .find(|item| item.state == QueueState::Queued)
                {
                    item.state = QueueState::Cancelled;
                    return Ok(());
                }
                if self.items.iter().any(|item| item.state.in_flight()) {
                    // Cancellation after dispatch is only a request until confirmed.
                    return Ok(());
                }
                Err(ModelError::NoItem)
            }
            QueueOp::CancelConfirm => {
                let Some(index) = self
                    .items
                    .iter()
                    .position(|item| item.state == QueueState::Dispatched)
                else {
                    return Err(ModelError::NoItem);
                };
                self.items[index].state = QueueState::Cancelled;
                Ok(())
            }
            QueueOp::Crash | QueueOp::Reconcile => {
                for item in &mut self.items {
                    if item.state.in_flight() {
                        item.state = QueueState::Unknown;
                    }
                }
                Ok(())
            }
            QueueOp::HumanMarkDelivered => {
                let Some(index) = self
                    .items
                    .iter()
                    .position(|item| item.state == QueueState::Unknown)
                else {
                    return Err(ModelError::NoItem);
                };
                self.items[index].state = QueueState::Acked;
                self.items[index].evidence = Some(AckEvidence {
                    kind: AckKind::Human,
                    source: "human".into(),
                    observed: "marked delivered".into(),
                    nonce: None,
                    observed_at: Timestamp::from_millis(u64::from(self.human_decisions + 1)),
                });
                self.human_decisions += 1;
                Ok(())
            }
            QueueOp::Resend => {
                let source = self
                    .items
                    .iter()
                    .find(|item| matches!(item.state, QueueState::Unknown | QueueState::Failed))
                    .cloned()
                    .ok_or(ModelError::NotResendable)?;
                let id = self.next_id;
                self.next_id += 1;
                self.items.push(ModelItem {
                    id,
                    state: QueueState::Queued,
                    attempts: 0,
                    nonce: None,
                    evidence: None,
                    retry_of: Some(source.id),
                });
                self.accepted += 1;
                Ok(())
            }
            QueueOp::PolicyChange => Ok(()),
        }
    }

    fn first_in_flight(&mut self) -> Result<&mut ModelItem, ModelError> {
        self.items
            .iter_mut()
            .find(|item| item.state.in_flight())
            .ok_or(ModelError::NoItem)
    }

    fn evidence(&mut self, kind: AckKind) -> AckEvidence {
        let nonce = self
            .items
            .iter()
            .find(|item| item.nonce.is_some() && item.state == QueueState::Dispatching)
            .and_then(|item| item.nonce.clone());
        self.nonce_seq += 1;
        AckEvidence {
            kind,
            source: "model".into(),
            observed: "observed".into(),
            nonce,
            observed_at: Timestamp::from_millis(self.nonce_seq),
        }
    }

    /// Checa invariantes depois de qualquer prefixo.
    pub fn check(&self) -> Result<(), QueueViolation> {
        if self.accepted != self.items.len() as u32 {
            return Err(QueueViolation::DuplicateSeq);
        }
        if self.dispatched_after_block {
            return Err(QueueViolation::MultipleInFlight);
        }
        if self.in_flight() > 1 {
            return Err(QueueViolation::MultipleInFlight);
        }
        for item in &self.items {
            if item.state == QueueState::Acked && item.evidence.is_none() {
                return Err(QueueViolation::AckWithoutEvidence);
            }
        }
        Ok(())
    }

    /// Replay determinístico: aplica a mesma sequência e exige o mesmo estado.
    pub fn replay(ops: &[QueueOp]) -> Self {
        let mut model = Self::new();
        for op in ops {
            let _ = model.apply(*op);
        }
        model
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn single_dispatch_and_ack_with_evidence() {
        let mut model = QueueModel::new();
        model.apply(QueueOp::Submit).unwrap();
        model.apply(QueueOp::Claim).unwrap();
        assert_eq!(model.in_flight(), 1);
        assert_eq!(model.apply(QueueOp::Claim), Err(ModelError::NotApplicable));
        model.apply(QueueOp::WriteAccepted).unwrap();
        model.apply(QueueOp::Ack).unwrap();
        assert_eq!(model.items()[0].state, QueueState::Acked);
        assert_eq!(model.adapter_writes(), 1);
        model.check().unwrap();
    }

    #[test]
    fn unknown_is_never_auto_resent() {
        let mut model = QueueModel::new();
        model.apply(QueueOp::Submit).unwrap();
        model.apply(QueueOp::Claim).unwrap();
        model.apply(QueueOp::WriteAmbiguous).unwrap();
        assert_eq!(model.items()[0].state, QueueState::Unknown);
        assert_eq!(model.apply(QueueOp::Claim), Err(ModelError::NoItem));
        assert_eq!(model.adapter_writes(), 1);
        model.apply(QueueOp::HumanMarkDelivered).unwrap();
        assert_eq!(model.items()[0].state, QueueState::Acked);
    }

    #[test]
    fn human_resend_creates_new_item() {
        let mut model = QueueModel::new();
        model.apply(QueueOp::Submit).unwrap();
        model.apply(QueueOp::Claim).unwrap();
        model.apply(QueueOp::WriteRejected).unwrap();
        model.apply(QueueOp::Resend).unwrap();
        assert_eq!(model.items().len(), 2);
        assert_eq!(model.accepted_messages(), 2);
        assert_eq!(model.items()[1].retry_of, Some(0));
        model.apply(QueueOp::Claim).unwrap();
        assert_eq!(model.adapter_writes(), 1, "resend usa nova tentativa");
    }

    fn op_strategy() -> impl Strategy<Value = QueueOp> {
        prop_oneof![
            Just(QueueOp::Submit),
            Just(QueueOp::Claim),
            Just(QueueOp::WriteAccepted),
            Just(QueueOp::WriteAmbiguous),
            Just(QueueOp::WriteRejected),
            Just(QueueOp::Ack),
            Just(QueueOp::AckBadNonce),
            Just(QueueOp::Timeout),
            Just(QueueOp::Cancel),
            Just(QueueOp::CancelConfirm),
            Just(QueueOp::Crash),
            Just(QueueOp::Reconcile),
            Just(QueueOp::HumanMarkDelivered),
            Just(QueueOp::Resend),
            Just(QueueOp::PolicyChange),
        ]
    }

    proptest! {
        #[test]
        fn invariants_hold_for_any_prefix(ops in prop::collection::vec(op_strategy(), 0..120)) {
            let mut model = QueueModel::new();
            for op in &ops {
                let _ = model.apply(*op);
                prop_assert!(model.check().is_ok(), "op {:?} violou {:?}", op, model.check());
                prop_assert!(model.items().len() <= model.accepted_messages() as usize);
            }
            prop_assert_eq!(model.items().len() as u32, model.accepted_messages());
        }

        #[test]
        fn replay_is_deterministic(ops in prop::collection::vec(op_strategy(), 0..80)) {
            let mut first = QueueModel::new();
            for op in &ops {
                let _ = first.apply(*op);
            }
            let second = QueueModel::replay(&ops);
            prop_assert_eq!(first, second);
        }

        #[test]
        fn blocked_state_never_receives_write(ops in prop::collection::vec(op_strategy(), 0..120)) {
            let mut model = QueueModel::new();
            for op in &ops {
                let before = model.clone();
                let _ = model.apply(*op);
                if *op == QueueOp::Claim {
                    for (old, new) in before.items().iter().zip(model.items()) {
                        if old.state.is_blocked_for_dispatch() {
                            prop_assert_eq!(new.attempts, old.attempts);
                        }
                    }
                }
            }
        }
    }
}
