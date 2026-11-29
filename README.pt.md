# ICQ Clone em Rust

*[Read in English](README.md)*

Um mensageiro no estilo dos clássicos dos anos 90/2000 (ICQ): cada usuário
recebe um número **UIN**, monta sua lista de contatos com autorização, troca
mensagens (inclusive offline), muda de status (Online, Away, N/A, DND,
Invisível...) e envia arquivos. Servidor e clientes são escritos em Rust.

> Projeto independente e educacional, sem ligação com o ICQ original. Ícones e
> sons são originais (desenhados/sintetizados no código).

## Componentes

| Crate | Binário | Descrição |
|---|---|---|
| `crates/protocol` | — | Protocolo compartilhado: mensagens JSON com prefixo de tamanho (4 bytes). |
| `crates/server` | `icq-server` | Servidor Tokio + SQLite + TLS. |
| `crates/client` | — | Biblioteca de cliente: conexão em segundo plano, TLS com pinning, modelo de estado, transferência de arquivos, sons. |
| `crates/gui` | `icq-gui` | Cliente gráfico (egui). |
| `crates/tui` | `icq-tui` | Cliente de terminal (ratatui). |

Os dois clientes usam a mesma biblioteca `icq-client`, então se comportam do
mesmo jeito e podem conversar entre si.

## Funcionalidades

- **Cadastro** com UIN sequencial atribuído pelo servidor (a partir de 100000).
- **Login** com senha (hash Argon2 no servidor); logar em outro lugar derruba a
  sessão antiga ("Your UIN was used to log in from another location").
- **Lista de contatos** com **autorização**: por padrão é preciso pedir
  permissão para adicionar alguém; o status só aparece depois da aprovação.
  Cada usuário pode desligar a exigência no perfil.
- **Status**: Online, Free for Chat, Away, N/A, Occupied, DND, Invisible
  (aparece offline para os outros), com **mensagem de ausência** enviada como
  resposta automática.
- **Mensagens** 1:1, inclusive para quem não está na lista.
- **Mensagens offline**: guardadas e entregues no próximo login.
- **Histórico** de conversas no servidor, carregado em páginas.
- **Indicador de digitação** ("fulano está digitando...").
- **Transferência de arquivos** retransmitida pelo servidor (até 2 GB), com
  aceitar/recusar, progresso e cancelamento.
- **Busca de usuários** por UIN, apelido, nome ou e-mail (opção "só online").
- **Perfil** (nome, e-mail, idade, gênero, cidade, país, "sobre") e troca de senha.
- **Sons** de notificação (nova mensagem, contato online, autorização, arquivo).
- **TLS**: o servidor gera um certificado autoassinado na primeira execução e os
  clientes fixam a impressão digital (TOFU, como o `known_hosts` do SSH). Se o
  certificado mudar, a conexão é recusada com um alerta, a menos que o usuário
  aceite explicitamente o novo.

## Como rodar

Requisitos: Rust estável (1.82+). Nenhuma biblioteca de sistema é necessária
para servidor e TUI (o SQLite é compilado junto).

```bash
# 1. Servidor (porta clássica 5190, dados em ./server-data)
cargo run --release -p icq-server

# 2. Cliente gráfico
cargo run --release -p icq-gui

# 3. Cliente de terminal
cargo run --release -p icq-tui
```

Para testar dois usuários na mesma máquina, use perfis separados:

```bash
cargo run -p icq-tui -- --config-dir /tmp/alice
cargo run -p icq-tui -- --config-dir /tmp/bob
```

### Opções do servidor

```
icq-server [--listen 0.0.0.0:5190] [--data-dir server-data] [--db arquivo.db]
           [--cert cert.pem --key key.pem] [--hostname meu.servidor.com]
           [--no-tls] [--name "Meu servidor"] [--motd "Bem-vindo!"]
```

- Sem `--cert/--key`, um certificado autoassinado é gerado em `data-dir`
  (inclua `--hostname` com o nome/IP público). A impressão digital SHA-256 é
  mostrada no log de inicialização; compare com a exibida pelo cliente no
  primeiro acesso.
- `--no-tls` desliga a criptografia (os clientes precisam de `--no-tls` ou da
  caixa "TLS" desmarcada).
- Log detalhado: `RUST_LOG=debug`.

### Onde ficam os dados do cliente

Configuração e certificados fixados ficam em `~/.config/icq-clone/` (Linux),
no diretório equivalente em macOS/Windows, ou onde `--config-dir` /
`ICQ_CLONE_HOME` apontar. Arquivos recebidos vão para `~/Downloads/ICQ Clone`.

## Cliente de terminal (TUI)

Teclas: `Tab` alterna entre lista e campo de mensagem, `↑↓` seleciona,
`Enter` abre a conversa/envia, `PgUp/PgDn` rola (PgUp carrega histórico
antigo), `F1` ajuda, `Esc` volta, `Ctrl+C` sai. Na tela de login, `F2` abre o
cadastro. Na lista: `i` detalhes do contato, `a` pedidos de autorização,
`t` transferências.

Comandos:

```
/msg <uin> [texto]        abre conversa (também com quem não é contato)
/add <uin> [mensagem]     adiciona contato (pede autorização se necessário)
/remove [uin]             remove contato
/auth <uin> yes|no [msg]  responde pedido de autorização (/auths lista)
/search [-o] <texto|uin>  busca usuários (-o: só online)
/info [uin]               detalhes do usuário
/status <s> [mensagem]    online, ffc, away, na, occupied, dnd, invisible
/send <caminho>           envia arquivo ao contato atual
/accept|/reject [id]      responde oferta de arquivo; /cancel <id>; /transfers
/history                  carrega mensagens antigas
/profile [campo valor]    vê/edita perfil (nick, first, last, email, age,
                          gender, city, country, about, auth on|off)
/passwd <atual> <nova>    troca a senha
/sound on|off · /logout · /quit
```

## Cliente gráfico (GUI)

![Lista de contatos, conversa e oferta de arquivo](docs/gui-chat.png)

Tela de login/cadastro, lista de contatos agrupada por status com ícones
coloridos, janelas de conversa flutuantes (Enter envia, Shift+Enter quebra
linha), arrastar e soltar arquivos na janela para enviar, janelas de busca,
pedidos de autorização, transferências com barra de progresso, perfil e
avisos temporários.

Opções: `--config-dir`, `--server`, `--no-tls`, `--auto-login` (usa UIN e
senha salvos) e `--open-chat <UIN>`.

No Linux a GUI precisa, em tempo de execução, das bibliotecas de janela
padrão do desktop (X11 ou Wayland, OpenGL e `libxkbcommon-x11`, presentes em
qualquer desktop comum; em Debian/Ubuntu mínimos: `apt install
libxkbcommon-x11-0 libgl1`).

![Busca de usuários](docs/gui-search.png)

## Protocolo

Cada quadro é `u32` big-endian com o tamanho + JSON (`{"type": "...", ...}`).
Cliente → servidor: `ClientMsg`; servidor → cliente: `ServerMsg` (veja
`crates/protocol/src/lib.rs`). Blocos de arquivo vão em base64 (32 KB por
bloco). O cliente envia `ping` a cada 30 s; o servidor fecha conexões ociosas
após 120 s.

Fluxo de arquivo: `file_offer` → servidor gera `transfer_id` (`file_offer_sent`)
e repassa ao destinatário → `file_respond` → `file_chunk`* → `file_done`.
Qualquer lado pode mandar `file_cancel`; a desconexão de um lado cancela.

## Testes

```bash
cargo test
```

Inclui um teste ponta a ponta (`crates/client/tests/end_to_end.rs`) que sobe
um servidor TLS real e dois clientes, exercitando cadastro, login, busca,
autorização, presença, invisível, digitação, mensagens com resposta
automática, transferência de arquivo (aceita e recusada), mensagens offline,
histórico, derrubada de sessão duplicada e recusa de certificado alterado.

## Notas de segurança

- Senhas: Argon2id com salt no servidor; atraso e limite de tentativas por
  conexão em login errado.
- "Salvar senha" guarda a senha em texto puro no arquivo de configuração do
  cliente (permissão 0600), como os clientes antigos faziam. Deixe desmarcado
  se não quiser isso.
- Nomes de arquivo recebidos são sanitizados (sem caminhos) e nunca
  sobrescrevem arquivos existentes.

## Changelog e licença

Mudanças por versão em [CHANGELOG.pt.md](CHANGELOG.pt.md). Distribuído sob a
licença MIT; veja [LICENSE](LICENSE).
