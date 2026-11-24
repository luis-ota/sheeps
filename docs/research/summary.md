# Sintese da pesquisa do Sheeps

**Data:** 24/11/2026  
**Natureza:** conclusoes e recomendacoes baseadas em documentacao publica. Nao houve teste pratico dos concorrentes nem do herdr-core nesta fase.

## 1. Oportunidade

O mercado ja tem workspace-chat na nuvem (`agentes.chat`, Grok Bot), apps locais de agentes (OpenBot, MausBot) e runtime de terminais (Herdr). A oportunidade do Sheeps nao e repetir nenhuma dessas superficies.

A proposta e um **plano de controle terminal-native, local-first e policy-first** para pessoas que ja executam varios agentes e precisam de:

- permissoes explicitas;
- aprovacao de acoes concretas;
- missoes reproduziveis;
- memoria versionavel;
- custo e auditoria por execucao;
- retomada confiavel;
- prova do trabalho entregue.

Detalhes e fontes: [concorrentes](competitors.md).

## 2. Papel do herdr-core

O `herdr-core` e o runtime certo para manter processos e terminais persistentes. Ele nao e sandbox, permission broker, fila, scheduler ou banco de memoria.

A separacao recomendada e:

> **Herdr executa; Sheeps decide, aprova e registra.**

O estado canonical do Sheeps fica em SQLite. O `hc` e a autoridade sobre processos vivos. Eventos do Core sao sinais e podem ser perdidos; o adaptador precisa reconciliar snapshots.

Detalhes e fontes: [estudo do herdr-core](herdr-core.md).

## 3. MVP recomendado

Uma TUI interativa e uma CLI local que resolvem bem um fluxo:

1. criar uma ovelha a partir de um template;
2. aponta-la para um pasto e uma cerca;
3. executar uma tarefa em um terminal Herdr;
4. mostrar trabalho, bloqueios e resultados;
5. exigir aprovacao humana para acoes sensiveis;
6. preservar artefatos, checks e auditoria;
7. permitir reutilizar o processo como template ou rotina.

Templates iniciais propostos: `reviewer`, `test-runner`, `fixer`, `watchdog` e `incident`.

Fora do MVP: chat de equipe, nuvem gerenciada, marketplace aberto, voz, computer use, multiplos providers com paridade total e sandbox proprio.

Detalhes: [produto e MVP](../product/mvp.md).

## 4. Arquitetura recomendada

- TUI interativa como superficie principal; CLI e JSON para automacao.
- Ratatui/Crossterm sao a recomendacao de stack para a TUI, com hit-testing, scroll e mouse proprios.
- A organizacao segue padroes observados em OpenCode/Herdr: workspace/tab/bot, sidebar, composer ancorado, palette unica e detalhes progressivos.
- Coordenador local single-writer.
- `HerdrPort` isolando JSON-RPC e capacidades do Core.
- SQLite WAL com outbox e reconciliacao.
- Policy Engine e Approval Service fora do terminal.
- Provider Adapters para CLIs/ACP/SDKs.
- Connector Broker para acoes externas.
- Plugins por subprocesso com protocolo versionado.
- Sandbox/VM externo para trabalho nao confiavel.

Detalhes: [arquitetura alvo](../architecture/target.md).

## 5. Stack recomendada

Rust + Clap + Tokio + rusqlite, com `hc` como dependencia externa. Go e a segunda opcao; TypeScript/Bun fica mais natural para plugins e tooling.

A decisao final deve considerar a experiencia da equipe e um spike real de integracao. As versoes observadas das bibliotecas nao devem ser tratadas como contrato antes desse teste.

Detalhes: [fundacao de engenharia](../engineering/foundation.md).

## 6. Riscos principais

1. **Seguranca:** politica de orquestracao nao substitui isolamento.
2. **Estado:** `idle`, `done` e exit zero nao provam sucesso.
3. **API preview:** o protocolo do Core pode mudar.
4. **Efeitos externos:** exactly-once nao existe; idempotencia e obrigatoria.
5. **Escopo:** nao transformar a CLI em outro chat ou marketplace.
6. **Adocao:** depender de `hc` e de CLIs autenticados ainda exige onboarding cuidadoso.
7. **Distribuicao:** macOS/Windows precisam de assinatura e smoke nativo.

## 7. Decisoes necessarias

As recomendacoes ainda nao estao aprovadas. As principais escolhas estao em [questoes em aberto](../open-questions.md); o processo de ADR esta em [decises arquiteturais](../decisions/README.md).

## 8. Proximo passo recomendado

Executar um spike tecnico, sem construir o produto completo:

- subir `hc` isolado;
- criar e observar terminais;
- validar OSC 7501, eventos e `missed`;
- testar restart e cancelamento;
- verificar container/devcontainer;
- medir reconciliação e custo;
- fechar as primeiras decisoes arquiteturais.

Somente depois iniciar o codigo do MVP.
