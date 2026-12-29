# Convenções do projeto

- App desktop nativo em Rust (egui/eframe sobre wgpu). Sem Electron, sem webview.
- Interface, mensagens de commit e documentação em português do Brasil.
- Cada fase em um branch próprio com pull request para revisão; uma mudança = um commit.
- Workspace Cargo em `crates/`: `stream-app` (interface), `stream-tema` (temas), `stream-core` (partes comuns) e
  `stream-capture` (captura de tela: `listar_fontes`, `Captura::iniciar`, `ultimo_quadro`; um módulo por
  sistema: `win.rs` com Windows Graphics Capture, `linux/` com GStreamer, `mac.rs` com ScreenCaptureKit e
  `outros.rs` respondendo "não suportado").
- `unsafe` proibido no workspace (`unsafe_code = "forbid"`). O `stream-capture` tem lints próprios:
  `unsafe` negado no crate e liberado no módulo de cada sistema, com um comentário `SAFETY:` em cada bloco.
- A captura no Windows mantém o MTA do COM vivo (`CoIncrementMTAUsage`); sem isso o app cai ao parar uma captura.
- A janela do app é excluída de qualquer captura (`esconder_da_captura(hwnd, esconder)`, `WDA_EXCLUDEFROMCAPTURE`;
  antes do Windows 10 2004 cai para `WDA_MONITOR`, janela preta). É a opção "Esconder o Stream da captura de tela"
  (`Configuracoes::esconder_da_captura`, padrão ligada), aplicada pelo app quando muda.
- Borda amarela do WGC: `Opcoes::mostrar_borda` (opção "Mostrar borda amarela durante a transmissão", padrão
  ligada). Desligar pede `GraphicsCaptureAccess::RequestAccessAsync(Borderless)` e usa `IsBorderRequired = false`,
  que só existe no Windows 11 / build 20348+ (`borda_pode_ser_desligada`); `Captura::borda()` diz o que aconteceu.
  A API não muda cor nem espessura.
- `stream-encode` (mesmas regras de `unsafe`): `codificador(config, destino)` devolve um `ConsumidorGpu` que a
  captura chama com a textura de cada quadro; processador de vídeo do D3D11 (BGRA → NV12, tamanho, faixas
  pretas) → encoder H.264 de hardware do Media Foundation (MFT assíncrono, thread própria). `GravadorMp4` grava
  os pacotes sem recodificar. O dispositivo D3D11 é o da captura (suporte a vídeo + proteção multithread).
- `stream-encode` também tem `Painel::pedir_quadro_chave()` (CODECAPI_AVEncVideoForceKeyFrame).
- `stream-net` (sem `unsafe`): WebRTC com o `str0m` (sans I/O, cripto `rust-crypto`, sem OpenSSL; o certificado usa
  aws-lc). Encontro em `encontro/`: `Convite` (32 caracteres Crockford: segredo + resumo da identidade de quem transmite, que quem assiste confere; Argon2id → sala SHA-256 + chave da sala),
  `cripto` (envelope XChaCha20-Poly1305 com a chave da sala; cada mensagem é JSON assinado pela `Identidade`
  Ed25519; oferta/resposta SDP cifradas de novo com X25519 efêmero do par), `protocolo` (Pedido → NaFila → Aceito →
  Resposta, Recusado, Saiu, Encerrada; quem assiste repete o pedido a cada 4 s) e o `Canal` da sala sobre
  WebSocket (`ws.rs`, thread com reconexão; o prazo de leitura vai no socket do próprio WebSocket porque no Windows
  ele não vale para cópias `try_clone`): `servidor.rs` (cliente do `stream-signal`) ou `nostr.rs` (eventos efêmeros
  tipo 25763 com etiqueta `t` = sala, chave Nostr descartável, BIP-340 com `k256`). TLS dos relays com rustls
  (provedor aws-lc instalado em `ws::conectar`). Quem transmite (`Transmissao`, thread `Anfitriao`) faz a oferta
  (SendOnly) só depois de `aceitar`; quem assiste (`Recepcao`) responde. `stun.rs` adiciona candidatos server
  reflexive (Google/Cloudflare, com DNS público de reserva se o do sistema falhar; `ConfigConexao::usar_stun`); `placas.rs`
  escolhe os IPs locais (IPv4, IPv6, VPN); `porta.rs` pede a porta ao roteador (UPnP/NAT-PMP/PCP,
  `abrir_porta`); sem TURN (tarefa futura). Cada sessão é uma thread que dorme numa fila
  única (`Entrada`); um socket UDP por IP local. `Emissor::enviar` nunca bloqueia o encoder. Código de segurança =
  FNV das duas impressões DTLS. Testes ponta a ponta em `crates/stream-net/tests` (servidor no próprio teste;
  `internet.rs` é `#[ignore]` e usa relays reais).
- `stream-net`, dentro da conexão: canal de dados `avisos` (`avisos.rs`, JSON de até 16 kB, avisos desconhecidos são
  ignorados): sinal de vida a cada 1 s, pessoas, pausa, resolução, permissão e desenho. `erros.rs`: `Causa` com
  código, lado e fim normal ou não; o app só escreve o texto. `qualidade.rs` (`Regente`, sem relógio próprio: recebe
  `agora`): BWE do str0m → taxa e resolução por pessoa, no máximo `MAX_VERSOES` = 2. Encerrar usa `Rtc::close()`
  e avisa antes; não voltar para `disconnect()`, que deixa o outro lado esperando ~20 s. Permissões de desenho são
  conferidas em quem transmite, nunca só em quem desenha.
- `stream-signal`: servidor de encontro (lib + bin, tungstenite síncrono, uma thread por conexão, salas em memória,
  `Limites` contra abuso, prazo total por leitura em `ComPrazo`). Protocolo em `crates/stream-signal/PROTOCOLO.md`;
  mudou o protocolo, atualize o documento.
- `stream-app`: `app.rs` tem a tela aberta e o que roda na `App::logic`, que continua com a janela minimizada ou
  escondida (transmissão, sons, ícone, overlays); `ui()` não roda nesse caso, então nada importante pode depender
  dela. `transmissor.rs` é o motor de quem transmite, sem desenho; `transmitir.rs` e `assistir.rs` são as telas.
  `perfil.rs` guarda configurações, conhecidos, temas e sons na pasta `Stream` do sistema; `chave.rs` protege a
  identidade (DPAPI, Keychain ou arquivo 0600) e nunca apaga uma que não abriu. `SERVIDOR_PADRAO` (stream-net)
  está vazio até existir um servidor público; a opção fica desligada.
- Textos: nenhum texto de tela no código. Cada um é uma chave em `textos/chaves.rs` com uma linha em cada arquivo de
  `idiomas/` (10 idiomas; um teste confere chaves e valores). Texto novo = chave nova nos dez.
- Aparência: cores, letras, bordas e medidas vêm de `visual::atual()`; use as peças de `visual/componentes.rs`. O tema
  é dado, nunca código: `stream-tema` lê as duas linguagens com limites de tamanho e listas fechadas de
  propriedades e ações. Pausar, encerrar, sair, aceitar, recusar e remover são protegidos. O editor é desenhado com
  o tema padrão. Saídas de emergência: `--tema-padrao` e Ctrl+Shift+T.
- Ícones: `marca.rs` calcula os dois desenhos, com as medidas das imagens que o usuário mandou. `logo` (dois
  retângulos que se cruzam, branco em preto) é o do programa: executável, atalhos, instaladores, Dock. `marca` (curvas
  em volta de uma cápsula) é o da barra de tarefas com o app aberto e o de perto do relógio.
  Mudou o desenho, rode `cargo run -p stream-app --example gerar_icones` e ajuste os dois SVG de `empacotar/`.
  `cor_da_barra.rs` acompanha a barra do sistema (Windows: `SystemUsesLightTheme`; Linux: portal; macOS: imagem
  modelo na barra de menus). O ícone da janela no Windows vai por
  `stream_capture::definir_icone_da_janela`, porque o winit/egui só troca o pequeno depois de aberta.
- Sons de aviso (`sons.rs` + `stream-audio/src/avisos.rs`): tocam só localmente. Onde a captura do PC inteiro não
  consegue deixar o Stream de fora (Linux, Windows antigo), ficam mudos durante essa captura.
- Overlays (`overlays/`): viewports transparentes no Windows, macOS e X11; `wayland.rs` usa layer-shell numa
  thread própria, desenhando na CPU. Sempre deixam o clique passar.
- X11: a janela capturada pode sumir a qualquer momento. `x11.rs` tem o `Vigia` que percebe, e `app.rs` registra
  um tratador para o winit não derrubar o app por erro de outra conexão X do processo.
- `stream-decode` (mesmas regras de `unsafe` do `stream-encode`): decodificador H.264 da Microsoft (MFT
  síncrono) com DXVA num dispositivo D3D11 próprio; textura NV12 → cópia de leitura → RGBA na CPU
  (`nv12_para_rgba`, BT.709, em faixas de linhas, uma thread por núcleo até 8: 4K a 60 quadros/s). Começa em
  quadro-chave e pede outro quando perde o fio.
- `stream-audio` (mesmas regras de `unsafe` do `stream-encode`): `CapturaDeSom::iniciar(FonteDeSom, destino)`
  (thread própria) entrega `PacoteDeAudio` Opus de 20 ms (`opus-pure`, Rust puro) com o momento da primeira
  amostra no mesmo relógio do vídeo (QPC em 100 ns, o `u64QPCPosition` do WASAPI; se faltar, estima pelo QPC de
  agora). `FonteDeSom::Aplicativo { pid }` = loopback de processo (`ActivateAudioInterfaceAsync`, inclui os
  filhos, build 19041+); `PcInteiro` = loopback de processo excluindo o próprio Stream ou, em Windows antigo,
  loopback clássico da saída padrão. 48 kHz, estéreo, 16 bits com `AUTOCONVERTPCM`. `listar_aplicativos` (sessões
  de som de todas as saídas, numa thread com COM MTA) e `processo_da_janela` (HWND → pid). `Reprodutor` (quem
  assiste): decodifica, guarda numa `Fila` por número de amostra e a thread da caixa de som (WASAPI compartilhado
  na saída padrão, reabre se cair) pede o som do momento em que cada trecho vai ser ouvido. `Sincronia`: atraso
  do som = max(pacotes de som mais lentos + 30 ms, média do atraso dos quadros de vídeo + 30 ms de decodificar e
  mostrar); a fila corrige desvios de leve (0,5 %) e salta acima de 100 ms. Só o som espera: a imagem nunca é
  atrasada. O `PROPVARIANT` (e o `VARIANT`) do crate `windows` chama `PropVariantClear` no `Drop`: um que só
  aponta para memória nossa (VT_BLOB da ativação) fica em `ManuallyDrop`, senão o app cai com 0xc0000374.
  Exemplo sem interface: `cargo run -p stream-audio --example som`. `ganho.rs`: `Limitador` (ganho até 500 %,
  ataque instantâneo, soltura ~150 ms, limiar 0,97, mesmo fator nos dois canais; ganho 1 abaixo do limiar não
  altera nada), usado em `CapturaDeSom::definir_ganho` (1 a 5, antes do Opus) e em `Reprodutor::definir_volume`
  (0 a 5). O app guarda os dois em `Configuracoes` (`ganho_do_som`, `volume_ao_assistir`, em %).
- `stream-net` também leva o som: a oferta tem uma mídia de áudio (Opus, sem RED) além do vídeo;
  `Emissor::enviar_som(&Som)`, `Recepcao::conectar_com_som(..., ao_receber_som)`. Vídeo e som de cada sessão
  usam a mesma origem de tempo (primeiro quadro ou pacote menos 10 s) no RTP; quem assiste recebe
  `tempo_100ns` e `chegada` em `QuadroRecebido` e `SomRecebido`.
- Picture-in-picture de quem assiste (`stream-app/src/pip.rs` + `assistir.rs`): botão PiP ou tecla P; P, Esc ou
  duplo clique voltam. Só comandos de viewport do egui (sem bordas, `AlwaysOnTop`, 480 × 270 pontos na proporção do
  vídeo, canto inferior direito da área útil do monitor via `stream_capture::area_util_do_monitor`); arrasta com
  `StartDrag` e redimensiona com `BeginResize` nas alças. A janela normal é anotada a cada quadro para voltar igual
  (posição, tamanho, maximizada, tela cheia). A conexão, o decodificador e o som não são tocados.
- Checar Windows e macOS num Linux: `cargo clippy --target ...` com um compilador C de mentira que cria objetos vazios
  (`CC_<alvo>` e `AR_<alvo>`), porque o aws-lc compila C; serve só para checar, não para gerar o programa.
- CI: ações fixadas por commit (o comentário diz a versão) e `cargo audit`. Para atualizar uma ação, troque o commit.
- Exemplo `cargo run --example ponta_a_ponta`: captura → encoder → rede → decodificador, sem interface.
- Prévia: nunca esperar a GPU no aviso de quadro (o Windows segura o dispositivo nesse aviso). A cópia é lida
  com `Map` sem espera, e a thread do quadro só usa `try_lock` no mutex da cópia; senão o encoder cai de
  60 para ~7 quadros/s ou as threads travam.
- Antes de commitar: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- O usuário testa com `cargo watch -x run` no Windows; Linux e macOS são conferidos pelo CI.
- Codec (fase 6): `stream_core::CodecDeVideo` (AV1 > HEVC > H.264). `ConfigConexao::codecs` = o que este PC
  codifica (quem transmite) ou decodifica (quem assiste); a resposta SDP fica com os comuns e quem transmite usa o
  melhor. Um encoder por codec em uso (`stream_encode::Grupo`/`codificadores`), na mesma captura; o
  `Emissor` manda a cada pessoa só os pacotes do codec dela. `Decodificador::enviar(codec, dados)` reabre ao
  trocar de codec. `GravadorMp4` só grava H.264.
- Linux (fase 6, sem `unsafe`): GStreamer 0.25 em captura (`ximagesrc` + x11rb no X11; portal ScreenCast do
  `ashpd` + `pipewiresrc` no Wayland, fonte única "Escolher tela ou janela"), encoder (VA, NVENC, x264/openh264; HEVC e
  AV1 só na placa, x265/svtav1 só com `STREAM_TESTE_SOFTWARE`), decoder e som (`pulsesrc` no monitor da saída
  ou `pipewiresrc target-object` do nó do aplicativo, achado no `pw-dump`). Relógio: `CLOCK_MONOTONIC` em 100 ns.
  Caixa de som no Linux e no Mac: `stream-audio/src/caixa_cpal.rs` (cpal). Atenção: `try_pull_sample(None)`
  espera para sempre.
- macOS (fase 6, macOS 13+, objc2 0.6): `stream-capture/src/mac.rs` (ScreenCaptureKit; `QuadroGpu` tem o
  `CVPixelBuffer` BGRA; o filtro do monitor tira o próprio app quando "esconder" está ligado; o módulo é
  público porque o som usa `conteudo`, `filtro_do_monitor` e `Fluxo`), `stream-audio/src/mac.rs` (som do
  SCStream de um monitor, 2 × 2 pixels; app só = filtro incluindo o app), `stream-encode/src/mac.rs`
  (VideoToolbox H.264/HEVC; `VTPixelTransferSession` reduz com faixas pretas para NV12 BT.709; saída AVCC vira
  Annex B) com `gravador_mp4.rs` (crate `mp4`), `stream-decode/src/mac.rs` (VideoToolbox, NV12 →
  `nv12_para_rgba`). Relógio: host time em 100 ns. Instalador: `empacotar/macos/criar-dmg.sh` (app universal
  com `lipo`, assinatura ad hoc, `.dmg` sem assinatura da Apple), job "Instalador do macOS" do CI. Daqui só dá
  para conferir com `cargo clippy --target aarch64-apple-darwin` (fora `stream-net`/`stream-app`, que
  precisam do aws-lc); o resto quem confere é o CI no Mac.
