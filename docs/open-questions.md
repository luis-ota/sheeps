# Questoes em aberto

Estas escolhas ainda dependem de validacao tecnica, preferencia de equipe ou decisao explicita do usuario. Itens marcados como **definidos pelo usuario** ja tem direcao, mas ainda podem precisar de especificacao. As demais recomendacoes nao estao aprovadas.

## Definidos pelo usuario em 25/11/2026

- **caixa do texto visivel:** todo texto do sistema e todo nome de exibicao de usuario, bot, canal e pasto e minusculo. Identificadores internos (`capataz`, `steward`, `bot_id`, ULIDs), chaves JSON e valores opacos nao mudam.
- **nome padrao do capataz:** `bento`, minusculo e editavel; `sheep capataz rename "x"` preserva o historico.
- **exemplos de produto:** comandos, mensagens, cards e portoes aparecem em minusculas.

## Questoes

As questoes 1–13 seguem pendentes; 14–27 sao propostas incorporadas em 25/11/2026.

| # | Questao | Opcoes | Recomendacao | Por que importa | Como decidir |
|---|---|---|---|---|---|
| 1 | Nome do binario | `sheep`, `sheeps` | `sheep`, singular | Comandos ficam naturais: `sheep new`, `sheep send`; o repo continua `sheeps` | Testar help e exemplos com usuarios do publico inicial |
| 2 | Superficie primaria | TUI-first; CLI-first | **TUI-first, definido pelo usuario** | A TUI deve ter qualidade OpenCode/Herdr e interacao completa por mouse e teclado; CLI segue como automacao | Detalhar padroes e viabilidade; ver [direcao de TUI](product/tui-direction.md) |
| 3 | Stack principal | Rust; Go; TypeScript/Bun | Rust | Melhor binario nativo, IPC e robustez para um coordenador duravel | Spike pequeno de RPC + SQLite + reconciliacao |
| 4 | Providers no MVP | Um adapter; tres engines | Um adapter validado + terminal generico | Evita promessa de paridade antes de entender status, sessoes e custo | Testar OpenCode/Codex com o agente falso e tarefas reais |
| 5 | Plataformas do MVP | Linux-only; Linux + macOS; incluir Windows | Linux + macOS preview; Windows depois | Core suporta os tres, mas assinatura e testes nativos aumentam escopo | Validar releases e smoke em cada SO |
| 6 | Isolamento padrao | Trusted local; container/VM; perfil configuravel | Container/VM para trabalho nao confiavel; trusted local opt-in | Cerca politica nao contem shell arbitrario | Teste de escape e amenizacao no spike de seguranca |
| 7 | Sandbox proprio ou externo | Implementar; integrar container/devcontainer/VM | Integrar solucao externa | Construir sandbox e um produto separado e arriscado | Comparar Docker, devcontainer e usuario Unix dedicado |
| 8 | Coordenador | Processo sob demanda; servico nativo | Sob demanda no MVP; servico depois | Menos superficie de instalacao; 24/7 pode ficar para fase seguinte | Medir recuperacao apos reboot e dormir do notebook |
| 9 | Atualizacao do `hc` | Dependencia separada; bundle assinado | Dependencia separada inicialmente | Preserva updates e licencas do Core; bundle exige mais supply chain | Medir abandono no onboarding por falta de `hc` |
| 10 | Licenca | Apache-2.0; MIT; outra | Apache-2.0, se houver intencao open source | Alinha com o Core e favorece ecossistema; decisao juridica/produto | Definir governanca, marca e eventual comercializacao |
| 11 | CI macOS/Windows | Somente InstaBox; excecao nativa | Excecao pequena em releases | Runner InstaBox e Linux; nao ha smoke nativo sem excecao | Aprovacao explicita por envolver custo zero e infraestrutura |
| 12 | Monetizacao | Open source local; planos de equipe/cloud | Cobrar por governanca/operacao, nao por IA | Evita revender tokens e competir apenas por preco | Validar disposicao a pagar apos beta |
| 13 | Representacao da ovelha | Face 8x3 sempre; mini sprite + face no detalhe; face compacta 2 linhas | Mini sprite na sidebar + face 8x3 no detalhe | Listas profissionais favorecem linhas compactas, mas a face fornecida e parte da identidade | Comparar legibilidade e densidade em 80x24 e 120x32 |
| 14 | Papel privilegiado | capataz como entidade nova; ovelha com template oficial | **ovelha normal com template `capataz`** | Reusa registry, run, cerca, rastro e portao; evita segundo modelo de dominio | Validar no onboarding e no toolset; ver [onboarding](product/onboarding-capataz.md) |
| 15 | Nome do papel | `capataz`; metafora canina (`cao pastor`) | `capataz` | O usuario ja nomeou assim; nao cria segunda metafora | Confirmar na revisao do documento |
| 16 | Nome de exibicao | `bento`; outro | `bento`, minusculo e trocavel | Segue a serie de nomes fofos; e apenas default | **definido pelo usuario** |
| 17 | "workspace" como entidade | pasto + maquina + cerca; workspace separado | **nao criar entidade**; usar `pasto` | Evita vocabulario duplicado entre arquitetura e produto | Revisar CLI e TUI |
| 18 | Canal no MVP | incluir recorte local; adiar | **incluir**: 5 canais, 1 pasto, 2–5 participantes | Cobre coordenacao sem importar chat de equipe | Testar isolamento de canal |
| 19 | Capataz executar `purge` | sim; apenas abrir portao | **apenas portao p2**; execucao humana | Destruicao nunca e automatica | Teste e2e de `pending_gate` |
| 20 | Capataz em aba propria | aba 1 + stripe; drawer | **aba 1 + stripe no rebanho** | Menor custo e maior descoberta | Snapshot e teste de navegacao |
| 21 | Quarentena do `purge` | 7 dias; apagar direto | **7 dias** com restauracao | Reduz dano de erro humano sem eternizar dados | Definir retencao e limpeza |
| 22 | Segundo humano no `a3` solo | bloquear; cool-down | **dupla confirmacao degradada** (step-up + cool-down) | Instalacao solo nao tem segundo aprovador | Documentar como degradacao explicita |
| 23 | Retencao de auditoria e transcricao | 1 ano/30 dias; outra | auditoria 1 ano, transcricao 30 dias, configuravel | Crescimento e privacidade | Medir uso apos f2 |
| 24 | `sheep.stop` | `a1`; `a2` condicional | **`a2` se houver artefato nao publicado** | Trabalho perdido e decisao real | Teste com artefato pendente |
| 25 | Capataz em Core/sessao separado | sim; compartilhar | **sim** | `stop` em arvore nao pode atingir o capataz | Spike de isolamento |
| 26 | Standing grant de `tell`/`pause` | 24 h; nao | **sim**, com contagem e ttl | Reduz fadiga de aprovacao em acao reversivel | Medir aprovacoes por dia |
| 27 | Liberacao do capataz | big bang; fases | **F0–F3**, com gate de seguranca/testes | Mutacoes amplas exigem suite de ataque verde e 0 operacao sem auditoria | Revisar gate entre fases; ver [arquitetura](architecture/capataz.md#13-fases-f0-f3-e-liberacao) |

## Antes de escrever codigo de produto

1. Fechar as questoes 1–4.
2. Executar o spike do Core: status, eventos, reconciliação, cancelamento e restart.
3. Validar isolamento e o modelo de aprovacao.
4. Criar os ADRs aceitos.
5. Implementar o lint/snapshot de minusculas antes de qualquer tela de produto.
6. Nao liberar mutacoes amplas do capataz antes do gate de seguranca/testes da fase F3.
7. So entao definir o primeiro release executavel.
