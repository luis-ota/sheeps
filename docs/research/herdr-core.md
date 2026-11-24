# Estudo do herdr-core

**Data de pesquisa:** 24/11/2026  
**Metodo:** documentacao publica e repositorios acessiveis. Nenhum experimento com o runtime foi executado nesta etapa.

## 1. Conclusao

O Sheeps deve usar **`herdr-core` (`hc`) como runtime de execucao**, nao o Herdr TUI.

A separacao correta e:

- **Herdr Core:** mantem processos, terminais, PTYs, eventos e comunicacao entre agentes.
- **Sheeps:** control plane responsavel por bots, runs, filas, permissoes, aprovacoes, memoria, conectores, auditoria e interface.
- **Agentes/provedores:** executam dentro dos terminais criados pelo Core.

O Core e uma boa base, mas **nao e sandbox, sistema de permissoes, fila, scheduler, banco de memoria ou normalizador de protocolos de agentes**. Essas responsabilidades precisam existir no Sheeps.

## 2. Core, TUI e App sao produtos distintos

| Componente | Papel | Uso recomendado no Sheeps |
|---|---|---|
| `herdr-core` / `hc` | Runtime headless de terminais persistentes | **Base obrigatoria** |
| Herdr TUI / `herdr` | Multiplexador com workspaces, deteccao de agentes por tela e plugins | Opcional como cliente; evitar como dependencia central |
| Herdr App | Cliente desktop/mobile construido sobre o Core | Referencia de UX, nao dependencia |

A documentacao confirma que TUI e App possuem servidores separados e nao compartilham agentes iniciados entre eles. [10]

## 3. Capacidades documentadas do Core

| Area | O que existe | Limite importante |
|---|---|---|
| **CLI** | `hc run`, `ls`, `get`, `attach`, `read`, `send`, `keys`, `wait`, `kill`, `label`, `keep`, `exec`, `file`, `put`, `events`, `machine`, `server`, `schema` | CLI e conveniente, mas gera processos adicionais; usar API no caminho quente |
| **API** | JSON-RPC 2.0 por socket Unix, named pipe no Windows ou stdin/stdout via `hc connect`; schema OpenRPC | API local sem autenticacao por cliente |
| **Runtime** | Servidor background e processos “holder” que mantem os terminais vivos | Processos rodam com o usuario do Core |
| **Sessoes** | `HC_SESSION` separa terminais e diretorio de estado | Sessoes nao sao fronteira de seguranca |
| **Terminais** | Criar, nomear, rotular, ler, enviar input, aguardar, interromper, anexar e observar | `blocked` nao impede chamadas forcadas |
| **Delegacao** | Terminais filhos; pais recebem mensagens e filhos terminam com o pai por padrao | `--outlive-parent` permite escopo maior |
| **Status** | Apenas o que o programa reporta por OSC 7501 | Core nao interpreta telas nem conhece marcas de agentes |
| **Eventos** | Criacao, status, exit, titulo, foreground, tamanho, documentos etc. | Historico de eventos nao e duravel; reconexao exige reconciliacao |
| **Persistencia** | Registros de terminais, telas, historico, maquinas, peers, documentos e logs | Estado nao e criptografado; pode conter segredos |
| **Documentos** | `doc.get`/`doc.set` com CAS, ate 1 MiB por valor | Nao substitui um banco relacional |
| **Maquinas** | Federacao de cores por SSH ou conexao customizada | SSH prove transporte/autenticacao; Core nao adiciona outra camada |
| **Atualizacao** | `server.restart` e update preservam programas em execucao por meio dos holders | Recuperacao apos perda do programa abre shell novo; nao reexecuta a tarefa |
| **Licenca** | Apache 2.0 | Permite construir e distribuir sobre o Core |

Fontes: README, comandos, API, seguranca e changelog do Core. [1–9]

## 4. O que o Core nao oferece

- Banco de bots, threads, runs ou aprovacoes.
- Fila duravel ou scheduler.
- RBAC, autenticacao de API ou isolamento por agente.
- Memoria semantica ou busca.
- Catalogo de ferramentas ou broker de credenciais.
- Garantia generica de retomar a conversa interna de um agente apos reboot.
- API de plugins, workspaces e deteccao por tela: essas capacidades pertencem ao **TUI**, nao ao Core.

## 5. Nuances criticas

1. **Status nao e conclusao.**  
   `idle`, `done`, `blocked`, `error` e ausencia de status tem semanticas diferentes. Saida com codigo zero tambem nao prova que a tarefa foi cumprida.

2. **Eventos nao sao log duravel.**  
   O Core pode enviar `missed`/`events_lost`. A sequencia reinicia quando o processo do Core reinicia. O banco do Sheeps deve ser a fonte da verdade. [4][5]

3. **Sessao nao e isolamento.**  
   Qualquer processo do mesmo usuario pode selecionar a mesma sessao e controlar seus terminais. [3]

4. **`hc kill` nao garante fim de todos os processos.**  
   No Unix, processos deliberadamente destacados com `nohup`/`setsid` podem sobreviver. Sandboxes devem ser destruidos como unidade. [2]

5. **API e preview 0.x.**  
   O protocolo esta na geracao 1, mas metodos e campos podem evoluir. Fixar versao e testar contrato e obrigatorio. [4][9]

## 6. Implicacoes para o Sheeps

- O adaptador do Core deve ser estreito e substituivel.
- O estado canonico de runs, politicas e aprovacoes fica fora do Herdr.
- O Sheeps precisa reconciliar snapshots apos reconexao.
- Nenhuma automacao deve inferir sucesso apenas por `idle` ou exit zero.
- Um terminal por run simplifica isolamento e auditoria.
- Aprovacoes do Sheeps devem proteger acoes externas estruturadas; prompts internos do provider vao para humanos no MVP.
- Multiplas maquinas podem entrar depois via SSH, sem mudar o dominio.

## 7. Validacoes necessarias

| Hipotese | Experimento | Criterio de aceite |
|---|---|---|
| Retomada da conversa do provider apos cold restart | Rodar tarefa, capturar session ID, encerrar Core e reiniciar host | Mesmo contexto recuperado ou fallback explicito sem rerun |
| Status OSC 7501 confiavel nos providers escolhidos | Testar sucesso, bloqueio, cancelamento e erro em cada CLI | Nenhum `idle` falso tratado como autorizacao para enviar input |
| `terminal.wait` distingue turno corretamente | Enviar varios prompts e observar `turn`, `started` e status | Cada prompt corresponde ao turno esperado |
| Core funciona bem em container | Subir `hc` e conectar via `hc connect`/stdio | Attach, eventos, upload e cancelamento funcionam |
| Reconciliacao cobre perda de eventos | Derrubar subscriber, atrasar leitura e reconectar | Estado final igual ao snapshot autoritativo |
| Atualizacoes nao quebram o adaptador | Testar versao minima, atual e preview | Contrato passa ou degrada com erro explicito |

A lista completa de experimentos esta na [arquitetura alvo](../architecture/target.md#12-incertezas-e-experimentos-necessarios).

## 8. Fontes

Acessadas em **24/11/2026**, salvo quando indicado:

1. [Herdr Core — visao geral](https://herdr.dev/core/)
2. [README do herdr-core](https://github.com/herdrdev/herdr-core)
3. [Seguranca e trust do herdr-core](https://github.com/herdrdev/herdr-core/blob/master/docs/security.md)
4. [API do herdr-core](https://github.com/herdrdev/herdr-core/blob/master/schema/README.md)
5. [OpenRPC schema do herdr-core](https://github.com/herdrdev/herdr-core/blob/master/schema/hc.openrpc.json)
6. [Referencia de comandos](https://github.com/herdrdev/herdr-core/blob/master/docs/commands.md)
7. [Templates de agentes](https://github.com/herdrdev/herdr-core/blob/master/docs/templates.md)
8. [Maquinas e SSH](https://github.com/herdrdev/herdr-core/blob/master/docs/machines.md)
9. [Changelog do Core — 0.1.22, 22/11/2026](https://github.com/herdrdev/herdr-core/blob/master/CHANGELOG.md)
10. [Herdr — distincao entre App, Core e TUI](https://herdr.dev/)
11. [Documentacao do Herdr TUI](https://herdr.dev/tui/docs/)
12. [Program Status Protocol — OSC 7501](https://www.superlogical.com/rex/docs/build/program-status)
