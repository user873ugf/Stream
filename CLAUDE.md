# Convenções do projeto

- App desktop nativo em Rust (egui/eframe sobre wgpu). Sem Electron, sem webview.
- Interface, mensagens de commit e documentação em português do Brasil.
- Cada fase em um branch próprio com pull request para revisão; uma mudança = um commit.
- Workspace Cargo em `crates/`: `stream-app` (interface), `stream-core` (lógica sem interface) e
  `stream-capture` (captura de tela: `listar_fontes`, `Captura::iniciar`, `ultimo_quadro`; um módulo por
  sistema, hoje `win.rs` com Windows Graphics Capture e `outros.rs` respondendo "não suportado").
- `unsafe` proibido no workspace (`unsafe_code = "forbid"`). Só o `stream-capture` tem lints próprios:
  `unsafe` negado no crate e liberado no módulo de cada sistema, com um comentário `SAFETY:` em cada bloco.
- A captura no Windows mantém o MTA do COM vivo (`CoIncrementMTAUsage`); sem isso o app cai ao parar uma captura.
- A janela do app é excluída de qualquer captura (`esconder_da_captura`, `WDA_EXCLUDEFROMCAPTURE`).
- `stream-encode` (mesmas regras de `unsafe`): `codificador(config, destino)` devolve um `ConsumidorGpu` que a
  captura chama com a textura de cada quadro; processador de vídeo do D3D11 (BGRA → NV12, tamanho, faixas
  pretas) → encoder H.264 de hardware do Media Foundation (MFT assíncrono, thread própria). `GravadorMp4` grava
  os pacotes sem recodificar. O dispositivo D3D11 é o da captura (suporte a vídeo + proteção multithread).
- `stream-encode` também tem `Painel::pedir_quadro_chave()` (CODECAPI_AVEncVideoForceKeyFrame).
- `stream-net` (sem `unsafe`): WebRTC com o `str0m` (sans I/O, cripto `rust-crypto`, sem OpenSSL; o certificado usa aws-lc). Quem
  transmite (`Transmissao`) escuta TCP na porta 47800+ só para trocar SDP (mensagens com tamanho de 4 bytes;
  `STREAM/1`, `OK`, `ERRO`) e saber quando alguém sai; o vídeo vai por UDP com ICE + DTLS-SRTP. Cada sessão é
  uma thread que dorme numa fila única (`Entrada`: pacotes UDP das threads de leitura, quadros, parar); um
  socket por IP local (127.0.0.1 e o da rede), sem STUN/TURN nesta fase. `Emissor::enviar` nunca bloqueia o
  encoder: fila cheia descarta e a sessão espera o próximo quadro-chave. Código de segurança = FNV das duas
  impressões DTLS. Teste ponta a ponta em `crates/stream-net/tests`.
- `stream-decode` (mesmas regras de `unsafe` do `stream-encode`): decodificador H.264 da Microsoft (MFT
  síncrono) com DXVA num dispositivo D3D11 próprio; textura NV12 → cópia de leitura → RGBA na CPU
  (`nv12_para_rgba`, BT.709). Começa em quadro-chave e pede outro quando perde o fio.
- Exemplo `cargo run --example ponta_a_ponta`: captura → encoder → rede → decodificador, sem interface.
- Prévia: nunca esperar a GPU no aviso de quadro (o Windows segura o dispositivo nesse aviso). A cópia é lida
  com `Map` sem espera, e a thread do quadro só usa `try_lock` no mutex da cópia; senão o encoder cai de
  60 para ~7 quadros/s ou as threads travam.
- Antes de commitar: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- O usuário testa com `cargo watch -x run` no Windows; Linux e macOS são conferidos pelo CI.
