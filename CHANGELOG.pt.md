# Changelog

*[Read in English](CHANGELOG.md)*

Todas as mudanças relevantes deste projeto são registradas aqui.

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/)
e o projeto adota o [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Não lançado]

## [0.1.0] - 2026-11-29

Primeira versão: servidor, biblioteca de cliente, cliente gráfico e cliente
de terminal.

### Adicionado

#### Protocolo (`icq-protocol`)
- Quadros JSON com prefixo de tamanho de 4 bytes (máx. 1 MB), mensagens
  `ClientMsg`/`ServerMsg` com versão de protocolo (`PROTOCOL_VERSION = 1`).
- Porta padrão 5190; dados binários de arquivo em base64, blocos de 32 KB.

#### Servidor (`icq-server`)
- Cadastro com UIN sequencial a partir de 100000; senhas com Argon2id.
- Login com limite de tentativas e atraso em senha errada; novo login com o
  mesmo UIN derruba a sessão anterior.
- Lista de contatos com pedidos de autorização (inclusive entregues offline) e
  opção de perfil para dispensá-los.
- Presença em tempo real: Online, Free for Chat, Away, N/A, Occupied, DND e
  Invisível (visto como offline), com mensagem de ausência e resposta
  automática.
- Mensagens 1:1 armazenadas em SQLite, entrega offline no login e histórico
  paginado.
- Indicador de digitação, busca de usuários (UIN, apelido, nome, e-mail,
  "só online"), perfil e troca de senha.
- Retransmissão de arquivos de até 2 GB com aceite/recusa, validação de ordem
  e tamanho, e cancelamento quando um lado sai.
- TLS com rustls; certificado autoassinado gerado na primeira execução e
  impressão digital SHA-256 exibida no log. Opção `--no-tls`.
- Desconexão de clientes ociosos após 120 s.

#### Biblioteca de cliente (`icq-client`)
- Conexão em thread própria com canais síncronos, utilizável por interfaces
  imediatas e de terminal; fila prioritária para controle e fila limitada
  para blocos de arquivo.
- Fixação do certificado na primeira conexão (TOFU) e recusa com alerta se ele
  mudar, salvo confirmação explícita.
- Modelo de estado compartilhado (contatos, conversas, não lidas, digitação,
  transferências, avisos) e sinais para a interface.
- Configuração persistente por perfil (`--config-dir` / `ICQ_CLONE_HOME`).
- Sons de notificação originais sintetizados em WAV e tocados pelo player do
  sistema.

#### Cliente gráfico (`icq-gui`)
- Telas de login e cadastro, lista de contatos agrupada por status com ícones
  desenhados no código, janelas de conversa flutuantes, arrastar e soltar
  arquivos, busca, autorizações, transferências com progresso, perfil,
  mensagem de ausência e avisos temporários.

#### Cliente de terminal (`icq-tui`)
- Formulários de login e cadastro, lista de contatos com símbolos de status e
  contadores de não lidas, painel de conversa com indicador de digitação e
  comandos `/msg`, `/add`, `/auth`, `/search`, `/status`, `/send`, `/accept`,
  `/history`, `/profile`, `/passwd` entre outros.

#### Projeto
- Testes ponta a ponta com servidor TLS real e dois clientes.
- README em inglês e português, licença MIT e capturas de tela da GUI.

[Não lançado]: https://github.com/edusouza/icq-clone/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/edusouza/icq-clone/releases/tag/v0.1.0
