# Direcao de TUI: Sheeps

**Status:** requisito de produto e estudo de interacao; sem implementacao.  
**Data:** 24/11/2026  
**Direcao definida pelo usuario:** TUI com acabamento no nivel de OpenCode e Herdr, totalmente interativa por mouse e teclado, com uma ovelhinha fofa representando cada bot.

## 1. Objetivo do estudo

Definir uma experiencia terminal-first que nao pareca um prototipo ASCII, mas uma ferramenta profissional de operacao de agentes. A metafora das ovelhas deve dar personalidade sem prejudicar densidade, legibilidade ou previsibilidade.

A TUI e a superficie principal proposta. A CLI permanece como camada complementar para automacao, scripts, CI e recuperacao.

## 2. Referencias de qualidade

- **OpenCode:** linguagem visual de ferramenta para desenvolvedores, navegacao rapida, foco em contexto e comandos.
- **Herdr:** visao de multiplos agentes, workspaces/maquinas, attach ao terminal real e operacao orientada a estado.
- **Sheeps:** soma identidade de ovelha, cerca, pasto, portao e rastro ao controle de agentes.

O estudo deve observar screenshots e documentacao oficiais, sem assumir que seja permitido copiar assets, marcas ou codigo.

## 3. Requisitos obrigatorios

### Interacao

- selecao e navegacao por mouse;
- selecao e navegacao por teclado;
- clique simples para selecionar;
- duplo clique para abrir detalhes ou anexar;
- scroll com roda do mouse;
- arrastar barras de rolagem ou paineis redimensionaveis, se viavel;
- botoes clicaveis para aprovacoes e acoes;
- tabs clicaveis e atalhos equivalentes;
- command palette pesquisavel;
- campo de busca de ovelhas;
- feedback visual imediato para hover, foco e selecao;
- areas clicaveis recalculadas apos resize;
- atalhos descobertos sem depender de memoria.

### Informacao

- sidebar com rebanho, maquinas e estados;
- area principal com lista ou cartoes de ovelhas;
- detalhe da ovelha selecionada;
- terminal ou stream de eventos;
- fila de portoes/aprovacoes;
- atividade e custos;
- badges de engine, pasto, cerca e duracao;
- estado textual, nunca apenas cor ou animacao.

### Personalidade

- uma ovelhinha distinta e reconhecivel por bot;
- expressoes e acessorios por estado;
- animacao discreta, sem distracao;
- nomes carinhosos opcionais, sem esconder identidade estavel;
- paleta pastel sobre fundo escuro;
- bordas, sombras e espacamentos consistentes;
- humor pontual, sem infantilizar operacoes criticas.

## 4. Arquitetura de informacao proposta

```text
┌──────────────────────────────────────────────────────────────────────┐
│ Sheeps                         laptop · box              ⌘ K          │
├───────────────┬──────────────────────────────────────────────────────┤
│ REBANHO       │ Rebanho        Portoes        Atividade              │
│ ▸ Mimosa   ~  │ ┌──────────────┬───────────────────────────────────┐ │
│   Pudim    !  │ │              │ Mimosa · reviewer                │ │
│   Nuvem    ✓  │ │   ovelhinha  │ opencode · ~/dev/sheeps           │ │
│   Bolota   z  │ │              │ cerca read · 2m12s                │ │
│   Canela   ×  │ │              │───────────────────────────────────│ │
│               │ │              │ revisando o diff de autenticacao  │ │
│ MAQUINAS      │ │              │ > eventos e saida do agente       │ │
│   laptop      │ │              │                                   │ │
│   box         │ └──────────────┴───────────────────────────────────┘ │
├───────────────┴──────────────────────────────────────────────────────┤
│ ↑↓ mover · enter abrir · espaço pausar · a aprovar · / buscar · ?     │
└──────────────────────────────────────────────────────────────────────┘
```

### Padroes observados e recomendados

O estudo de OpenCode e Herdr TUI sugere:

- tres niveis: **Workspace/Pasto -> Sessao/Tab -> Ovelha**;
- sidebar esquerda, conteudo central e inspector opcional;
- linhas de duas camadas: identidade/estado e workspace/tarefa/idade;
- filtro **Needs you** sem reordenar continuamente a lista;
- sessao persistente separada da aba aberta;
- composer ancorado com **Send / Steer / Queue** explicito;
- registry unica de comandos para palette, menus e atalhos;
- scroll independente por painel e acompanhamento de timeline;
- clique, duplo clique, arraste de divisor, menu de contexto e scroll regional;
- detalhes progressivos e acoes de erro **Details / Copy / Retry**.

A tensao entre a face 8x3 e listas compactas permanece aberta. A recomendacao inicial e mini sprite na sidebar e face completa no cartao/detalhe. Veja o [estudo de padroes de UX](../research/tui-ux-patterns.md).

## 5. Inventario de interacoes

| Elemento | Mouse | Teclado | Resultado |
|---|---|---|---|
| Ovelha na sidebar | clique | `↑`/`↓`, `j`/`k` | Seleciona e atualiza o detalhe |
| Cartao/linha da ovelha | clique simples | setas | Seleciona |
| Cartao/linha da ovelha | duplo clique | `Enter` | Abre detalhe expandido |
| Terminal | clique | `Enter` ou `a` | Foco/anexa ao terminal real |
| Aprovar | clique no botao | `a` | Aprova acao exata |
| Recusar | clique no botao | `d` | Abta justificativa e recusa |
| Abas | clique | `1`, `2`, `3`, `Tab` | Alterna Rebanho/Portoes/Atividade |
| Busca | clique no campo | `/` | Filtra ovelhas |
| Command palette | clique no botao | `Ctrl+K` ou `:` | Busca comandos |
| Ajuda | clique | `?` | Mostra atalhos |
| Scroll | roda | `PgUp`/`PgDn`, `Ctrl+U`/`Ctrl+D` | Move viewport |
| Fechar overlay | clique no X | `Esc` | Volta ao contexto anterior |
| Sair | botao | `q` | Confirma se houver trabalho ativo |

## 6. Face de referencia

O usuario forneceu esta face compacta como direcao visual:

```text
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

Ela deve ser a base da identidade das ovelhinhas:

- geometria fixa de **8 colunas por 3 linhas**;
- celulas de terminal nao sao pixels quadrados: usar proporcao proxima de **1:1,6 a 1:2** ao traduzir para SVG ou canvas;
- contorno claro representa a la;
- espacos negativos formam os olhos;
- area central sugere o focinho;
- funciona tambem em terminal sem truecolor;
- badges de estado ficam ao lado, sem poluir a face;
- variacoes de escala e expressao serao estudadas sem perder a silhueta.

Previa terminal reutilizavel: [`docs/assets/sheep-faces.sh`](../assets/sheep-faces.sh). Execute com `./docs/assets/sheep-faces.sh` ou `./docs/assets/sheep-faces.sh --plain`.

## 7. Acessorios de referencia

O usuario forneceu estes acessorios para variar a personalidade das ovelhas. Eles sao referencias visuais textuais, ainda sem implementacao.

### Bow

```text
 ▄▀█▀▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### Crown

```text
 ▄ ▄ ▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### Flower

```text
    ▄
  ▄▀█▀
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### Headphones

```text
 ▄▀▀▀▀▀▀▄
▓██▀▀▀▀██▓
▓█▄▀  ▀▄█▓
 ▀██▄▄██▀
```

### Top Hat

```text
 ▄▄▄▄▄▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### Witch Hat

```text
   ▄█
 ▄▄▄▄▄▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### Regras propostas

- no maximo um acessorio por ovelha;
- o acessorio nao substitui o badge textual de estado;
- a face base de 8 colunas permanece reconhecivel;
- versoes compactas podem omitir o acessorio em telas estreitas;
- cor e ornamentos sao opcionais para `NO_COLOR` e terminais simples;
- a associacao entre acessorio e papel e uma hipotese de design, nao uma decisao de produto.

| Acessorio | Associacoes possiveis a validar |
|---|---|
| Bow | reviewer, release-drafter, tarefa concluida com cuidado |
| Crown | ovelha lider, resultado aceito, papel de coordenacao |
| Flower | watchdog, monitoramento, rotina tranquila |
| Headphones | voz, reunioes, escuta de eventos — fora do MVP atual |
| Top Hat | release, mudanca formal, trabalho de apresentacao |
| Witch Hat | incidente, vigia noturna, investigacao |

## 8. Estados e expressoes das ovelhas

| Estado | Expressao | Acessorio | Cor |
|---|---|---|---|
| Trabalhando | olhos atentos, sorriso | linha de movimento ou flor | verde-menta |
| Precisa de voce | olhos arregalados | balao `!` | amarelo |
| Pronta | olhos felizes | check ou lacinho | verde |
| Na pastagem | olhos sonolentos | `z` | lavanda |
| Precisa de ajuda | boca preocupada | bandagem ou `×` | coral |
| Desconhecido | uma interrogacao | `?` | cinza |

A animacao nunca deve ser a unica indicacao de estado. O texto do badge e obrigatorio.

## 9. Linguagem visual proposta

- fundo verde-escuro ou carvao, nao preto puro;
- la creme para as ovelhas;
- rosto com pele clara e olhos escuros;
- accent mint para foco e trabalho;
- amarelo para aprovacoes;
- coral para falhas;
- lavanda para ociosidade;
- bordas arredondadas e espacamento generoso;
- tipografia monoespacada do terminal;
- texto visivel, rotulos e nomes de exibicao em minusculas; ids e valores opacos preservados;
- largura minima para nao quebrar arte ou tabelas;
- fallback compacto para terminais estreitos;
- suporte a `NO_COLOR` e terminals sem truecolor.

## 10. Cor por personagem

Sim, e viavel colorir cada celula dos blocos que formam a ovelha. A TUI pode aplicar cor de primeiro plano e de fundo por caractere, mantendo a arte exatamente como foi desenhada.

### Suporte tecnico verificado

- Ratatui 0.30.2 oferece cores ANSI, `Color::Indexed(u8)` para 256 cores e `Color::Rgb(u8, u8, u8)` para truecolor.
- `Style` permite definir `fg`, `bg` e modificadores por span, linha ou celula.
- Crossterm 0.29 oferece as mesmas familias de cor para o backend de terminal.
- A documentacao do Ratatui alerta que nem todo terminal suporta truecolor e que o backend Crossterm nao faz downgrade automatico confiavel. Portanto, o Sheeps deve mapear tokens de cor para o nivel suportado.

### Paleta proposta

| Token | Hex | Uso |
|---|---|---|
| Wool | `#FCFCF8` | contorno e corpo da ovelha |
| Face | `#5B4536` | olhos e detalhes escuros |
| Skin | `#E8BAA8` | area central do rosto e focinho |
| Blush | `#F297A6` | lacos e acessorios rosados |
| Shadow | `#A5A8A4` | sombra suave dos blocos externos |
| Mint | `#8BDDB5` | trabalho, foco e sucesso |
| Honey | `#F6CD74` | aprovacao e atencao |
| Coral | `#F08080` | falha e ajuda |
| Lavender | `#BEAAEB` | ociosidade e descanso |
| Pasture | `#101814` | fundo principal |
| Panel | `#1C2720` | paineis e cartoes |
| Ink | `#EBEFE0` | texto principal |
| Muted | `#92A491` | texto secundario |

### Como colorir sem alterar a silhueta

- `█` do contorno externo: **Wool**;
- area central do rosto: fundo **Skin**;
- os dois `▀` da segunda linha: **Face**, mantendo os olhos escuros;
- o `▄▄` central da terceira linha: **Wool**, mesma cor do pelo;
- blocos `▀` das extremidades: **Shadow**;
- espacos vazios fora da area de pele: transparentes, deixando aparecer o fundo do painel;
- Bow: **Blush**;
- Flower: petalas rosadas e centro **Honey**;
- Crown: **Honey** com detalhes claros;
- Headphones: **Lavender** ou **Mint**;
- Top Hat: **Face** com fita **Blush**;
- Witch Hat: **Lavender** escuro com fita **Mint**;
- badge de estado: cor semantica, sempre acompanhado de texto.

### Fallback e acessibilidade

1. **Truecolor:** usar os tokens RGB acima.
2. **256 cores:** aproximar cada token para `Color::Indexed`.
3. **16 cores:** usar ANSI claro/escuro equivalente.
4. **`NO_COLOR` ou terminal sem cor:** manter a arte, os badges textuais e a hierarquia por negrito/bordas.
5. Nunca usar piscar como indicador de estado.
6. Verificar contraste do texto sobre painel e legibilidade da la sobre o fundo.
7. Disponibilizar tema claro ou alto contraste como estudo futuro.

### Fontes

Consultadas em **24/11/2026**. A cota do Context7 estava indisponivel; a confirmacao veio da documentacao oficial:

- [Ratatui 0.30.2 — Color](https://docs.rs/ratatui/0.30.2/ratatui/style/enum.Color.html)
- [Ratatui 0.30.2 — Style](https://docs.rs/ratatui/0.30.2/ratatui/style/struct.Style.html)
- [Crossterm 0.29 — Color](https://docs.rs/crossterm/0.29.0/crossterm/style/enum.Color.html)

## 11. Perguntas de pesquisa

1. Como OpenCode organiza sidebar, detalhe, input e command palette?
2. Como Herdr apresenta multiplos agentes, maquinas e attach?
3. Quais eventos de mouse o Crossterm entrega de forma confiavel?
4. Como implementar hit-testing sem acoplar UI ao dominio?
5. Como manter areas clicaveis corretas apos resize e scroll?
6. Como distinguir clique, duplo clique e drag sem tremer a selecao?
7. Qual comportamento de foco ao alternar entre painel e terminal?
8. Como acessar todas as acoes por teclado, incluindo menus de contexto?
9. Como representar muitos bots sem perder a identidade visual?
10. Como testar interacao sem depender de um terminal humano?

As perguntas 1–6 ja tem resposta preliminar nos estudos de [padroes de UX](../research/tui-ux-patterns.md) e [interacao tecnica](../research/tui-interaction.md): organizacao visual, estados, eventos de mouse, hit-testing, resize, scroll e clique duplo. As demais permanecem abertas para a fase de design detalhado.

## 12. Criterios para uma futura implementacao

- toda acao visivel tem equivalente por teclado;
- todo botao tem area de clique estavel e feedback;
- navegacao por mouse nao exige coordenadas memorizadas;
- redimensionamento nao perde selecao ou foco;
- scroll nao move elementos clicaveis incorretamente;
- `unknown` nunca e apresentado como sucesso;
- acoes sensiveis pedem confirmacao explicita;
- terminal e restaurado ao sair, inclusive em erro;
- renderizacao funciona sem cor e sem Unicode ornamental;
- testes de snapshot e interacao cobrem os fluxos principais.

## 13. Referencia de animacao

O usuario forneceu um exemplo Python de rebanho animado. Ele serve como referencia de movimento, nao como codigo do projeto.

### Padrao observado

- fundo escuro em tela cheia;
- cursor oculto durante a animacao;
- label de cada ovelha fixo;
- sprite sobe uma linha em um padrao de onda;
- fase deslocada por ovelha;
- cadencia de **180 ms** por frame;
- limpeza final com cursor visivel, reset e tela limpa.

### Correcao de cor

Na nova versao, a area central do rosto usa **Skin** como cor de fundo. Nao e mais necessario pintar bochechas com `blush`:

```python
bg_skin = '\x1b[48;2;232;186;168m'
f"{wool}█▄{face}▀{bg_skin}  {face}▀{wool}▄█"
```

### Boas praticas para uma futura TUI

- animar no maximo working ou selecao;
- oferecer opcao de desligar movimento;
- respeitar reducao de movimento do sistema;
- limitar a taxa de quadros;
- pausar animacao quando a janela perder foco;
- nao animar falhas, aprovacoes ou estados criticos;
- label e badge textual permanecem fixos e legiveis;
- usar o ciclo de renderizacao do Ratatui, nao ANSI manual, na implementacao final;
- garantir que `Esc`, erro e panic restaurem cursor e terminal.

### Riscos do exemplo

- ocupa mais de 50 linhas; precisa de adaptacao para terminais 24x80;
- redesenha manualmente areas fixas;
- nao trata resize;
- nao tem fallback sem cor ou sem movimento;
- usa `python3` direto; futuros exemplos locais devem seguir a regra do projeto e usar `uv`.

## 14. Limite desta fase

Este documento e um **estudo de direcao**. Nao autoriza criacao de codigo, prototipo ou release. Os padroes observados e a viabilidade tecnica serao consolidados em documentacao antes de qualquer implementacao.
