//! Repositório de tentativas.
//!
//! As operações de tentativa vivem em [`super::runs`] porque criação,
//! finalização, evento e outbox precisam compartilhar exatamente a mesma
//! transação do run. Este módulo fica como fronteira conceitual para quando as
//! portas de `sheeps-core` forem introduzidas.
