# Questoes em aberto

Estas escolhas ainda dependem de validacao tecnica, preferencia de equipe ou decisao explicita do usuario. Itens marcados como **definidos pelo usuario** ja tem direcao, mas ainda podem precisar de especificacao. As demais recomendacoes nao estao aprovadas.

| # | Questao | Opcoes | Recomendacao | Por que importa | Como decidir |
|---|---|---|---|---|---|
| 1 | Nome do binario | `sheep`, `sheeps` | `sheep`, singular | Comandos ficam naturais: `sheep new`, `sheep send`; o repo continua `sheeps` | Testar help e exemplos com usuarios do publico inicial |
| 2 | Superficie primaria | TUI-first; CLI-first | **TUI-first, definido pelo usuario** | A TUI deve ter qualidade OpenCode/Herdr e interacao completa por mouse e teclado; CLI segue como automacao | Detalhar padroes e viabilidade; ver [direcao de TUI](product/tui-direction.md) |
| 3 | Stack principal | Rust; Go; TypeScript/Bun | Rust | Melhor binario nativo, IPC e robustez para um coordenador duravel | Spike pequeno de RPC + SQLite + reconciliação |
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

## Antes de escrever codigo de produto

1. Fechar as questoes 1–4.
2. Executar o spike do Core: status, eventos, reconciliação, cancelamento e restart.
3. Validar isolamento e o modelo de aprovacao.
4. Criar os ADRs aceitos.
5. So entao definir o primeiro release executavel.
