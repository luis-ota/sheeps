-- 0009: converte o edge legado do v8 para as tabelas canônicas.
--
-- A migration 0008 foi publicada em dois formatos: bancos antigos mantinham
-- `automation_approvals`/`automation_audit` e guardavam agregados de domínio em
-- `settings`; bancos novos já usam colunas canônicas. O hook Rust registrado
-- para esta migration inspeciona o schema e aplica somente o que falta, dentro
-- da mesma transação: cópias, tradução de IDs e remoção das tabelas legadas.
ALTER TABLE audit_events ADD COLUMN legacy_id TEXT;
CREATE UNIQUE INDEX audit_events_legacy_id ON audit_events(legacy_id);
