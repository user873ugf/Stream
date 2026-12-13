# Stream

App desktop nativo, em Rust, para transmitir a tela para até 3 amigos por conexão P2P direta e cifrada.
Roda em Windows 10/11, macOS 13+ (Apple Silicon e Intel) e Linux (Wayland ou X11).

## Estrutura

| Pasta | O que tem |
| --- | --- |
| `crates/stream-app` | O app com interface (egui sobre wgpu). Gera o executável `stream`. |
| `crates/stream-core` | Partes comuns sem interface. Codificação e rede entram aqui nas próximas fases. |
| `crates/stream-capture` | Captura de tela: lista monitores e janelas e entrega os quadros. Windows Graphics Capture no Windows, GStreamer no Linux (X11, ou portal do Wayland com PipeWire) e ScreenCaptureKit no macOS. |
| `crates/stream-audio` | Som: captura de um aplicativo só ou do PC inteiro (WASAPI no Windows, GStreamer/PipeWire no Linux, ScreenCaptureKit no macOS), Opus em Rust puro e reprodução sincronizada com a imagem. Nada é gravado. |
| `crates/stream-encode` | Codificação AV1, HEVC ou H.264 na placa de vídeo: Media Foundation no Windows, GStreamer no Linux (VA-API, NVENC; x264 como reserva), VideoToolbox no macOS. Grava clipes .mp4 de teste. |
| `crates/stream-net` | Rede: convite curto, sala de espera, identidade e conexão direta (P2P) e cifrada entre os PCs por WebRTC (ICE com STUN, DTLS-SRTP). |
| `crates/stream-signal` | Servidor de encontro (opcional): junta quem transmite e quem assiste e repassa mensagens cifradas. Protocolo em `crates/stream-signal/PROTOCOLO.md`. |
| `crates/stream-decode` | Decodificação de quem assiste (AV1, HEVC ou H.264), na placa de vídeo quando der: Media Foundation no Windows, GStreamer no Linux, VideoToolbox no macOS. |
| `.github/workflows/ci.yml` | CI: formatação, clippy, testes e build em Windows, Linux (x86_64 e ARM64) e macOS (Apple Silicon e Intel), e os instaladores do Windows (.exe) e do Mac (.dmg). |
| `empacotar/macos` | Info.plist, instruções e o script que monta o `Stream.app` e o `.dmg`. |
| `empacotar/windows` | Script do Inno Setup que monta o instalador `.exe` do Windows. |

## Preparar o Windows (uma vez)

1. Visual Studio Build Tools com "Desenvolvimento para desktop com C++".
2. Rust: baixe e rode o `rustup-init.exe` de <https://rustup.rs>.
3. Git: <https://git-scm.com/download/win>.
4. Recarregamento automático (opcional, recomendado):

   ```powershell
   cargo install cargo-watch --locked
   ```

## Rodar

Na pasta do projeto:

```powershell
cargo run
```

A primeira vez demora alguns minutos (baixa e compila as dependências). Depois é rápido.

### Testar a captura (Windows 10 versão 1903 ou mais novo)

1. Clique em **Transmitir**.
2. À esquerda aparecem os **Monitores** e as **Janelas** abertas, com o programa de cada uma.
3. Clique em um item: a prévia ao vivo aparece à direita, com a resolução e os quadros por segundo.
4. Clique em outro item para trocar, em **Parar** para encerrar e em **← Voltar** para a tela inicial.

Abaixo da prévia fica a linha **Envio**: o encoder da sua placa de vídeo (por exemplo "NVIDIA H.264 Encoder
MFT"), o tamanho do vídeo, os quadros por segundo e a taxa de bits. Com a tela parada a taxa cai, o que é
normal. Em **Envio** dá para escolher 720p, 1080p, 1440p, 4K (2160p) ou Original (o tamanho da tela, até 4K). O vídeo
nunca sai maior que a tela: com uma tela menor que a opção escolhida, ele sai do tamanho da tela. O botão **Gravar 10 s de teste** salva o
vídeo codificado em `Vídeos\Stream\teste-1.mp4` (depois `teste-2.mp4`...); **Abrir pasta** mostra o arquivo.
Esse botão é só para testar: ele aparece apenas no `cargo run` (build de desenvolvimento) e some na versão de
lançamento (`cargo build --release`). O app final não grava nada.

### Como as pessoas se acham (modo de encontro)

Quem transmite recebe um **convite** curto, por exemplo `k7m2-q9xa-4rtz-p8wd`, e manda para os amigos. O
convite não tem o seu IP. Para os dois PCs se acharem, o app usa um **modo de encontro**, escolhido em
**Configurações** (os dois lados precisam usar o mesmo):

- **Descentralizado (padrão)**: usa relays Nostr públicos (servidores abertos de mensagens, mantidos por
  várias pessoas). Não precisa de nenhum servidor do Stream; funciona assim que o app abre.
- **Servidor próprio**: o endereço de um servidor `stream-signal` (deste repositório) que você hospeda.
  Veja como rodar e o protocolo em `crates/stream-signal/PROTOCOLO.md`.
- **Servidor padrão do Stream**: ainda desligado, porque não há um servidor público hospedado.

Em todos os modos o servidor ou os relays só repassam mensagens **cifradas com a chave do convite**: não
sabem quem é quem, não veem o IP de ninguém e não conseguem forjar nem trocar mensagens. Quem transmite
**aprova cada pessoa** (sala de espera) antes de qualquer endereço ser enviado, e só para ela. Tudo é assinado
com a **identidade** de cada PC (aparece em Configurações, ex.: `7f3k-q2m9`); o app lembra quem você já
aceitou e avisa se alguém aparecer com o mesmo nome e outra identidade. O vídeo vai direto de um PC para o
outro, cifrado (DTLS-SRTP), e o **código de segurança** de 6 dígitos tem que ser igual nos dois lados.

Para atravessar o roteador de casa o app pergunta o endereço público a servidores **STUN** do Google e da
Cloudflare (dá para desligar em Configurações). Limitação: em redes com **NAT simétrico** (algumas redes 4G e
de empresas) a conexão direta pode não abrir; resolver isso exigiria um relay (TURN), que este app não usa.

### Testar a transmissão com duas janelas no mesmo PC

1. Abra o app duas vezes. Com o `cargo watch -x run` já rodando num terminal, abra outro terminal na pasta do
   projeto e rode `cargo run` (ou rode `target\debug\stream.exe` duas vezes).
2. Na primeira janela: **Transmitir**, escolha um monitor ou uma janela e clique em **Abrir transmissão**.
   Aparece o **Convite** e, ao lado, se o encontro conectou (ex.: "3 de 4 relays conectados"). Clique em
   **Copiar**. Se o Windows perguntar sobre o firewall, clique em **Permitir acesso**.
3. Na segunda janela: **Assistir**, cole o convite (Ctrl+V) e clique em **Conectar**. Ela mostra "Na sala de
   espera: esperando ... aprovar".
4. Na primeira janela aparece "**... quer assistir**", com a identidade da pessoa e se é a primeira vez.
   Clique em **Aceitar** (ou **Recusar**).
5. Em um ou dois segundos o vídeo aparece. A linha de cima mostra de quem é a transmissão, "conexão direta e
   cifrada" e o **código de segurança**; na primeira janela a pessoa aparece com o mesmo código.
6. **Tela cheia** (ou duplo clique no vídeo) amplia; **Esc** volta. **Sair** desconecta; **Remover** tira uma
   pessoa; **Encerrar transmissão** (ou **Parar**) fecha para todos.

No mesmo PC as duas janelas usam a mesma identidade (é o mesmo usuário), então o nome aparece igual dos dois
lados; isso é normal no teste.

**Testar com o servidor próprio no mesmo PC** (sem depender da internet): num terceiro terminal rode

```powershell
cargo run -p stream-signal
```

Nas duas janelas, em **Configurações**, escolha **Servidor próprio**, endereço `127.0.0.1:47900`, clique em
**Testar conexão** (deve dizer "Conectado ao servidor") e volte. Depois siga os passos acima.

**Com outro PC** (na mesma rede ou pela internet): os dois no mesmo modo de encontro; mande o convite por
mensagem e aceite o pedido quando aparecer. Para o servidor próprio ser alcançado de fora, ele precisa estar
num endereço público (um VPS, ou a porta 47900 aberta no roteador).

Até 3 pessoas podem assistir ao mesmo tempo.

Também há testes sem interface. O primeiro captura o monitor, transmite para uma recepção no mesmo PC (com
convite e aprovação, por um servidor de encontro aberto no próprio teste) e decodifica; o segundo conecta
pela internet de verdade, usando os relays Nostr e STUN:

```powershell
cargo run --example ponta_a_ponta -- 8
```

O primeiro envia em 1080p; para medir outra resolução, antes rode `$env:STREAM_ENVIO = "4k"` (ou `720p`,
`1440p`, `original`). No fim ele mostra os quadros por segundo enviados e decodificados.

```powershell
cargo test -p stream-net --test internet -- --ignored --nocapture
```

### Testar o som

1. Abra um jogo ou um vídeo com som (por exemplo, no navegador) e deixe tocando.
2. Na janela que transmite, escolha a **janela** do jogo. A linha **Som** mostra "Automático: só jogo.exe"
   e uma barrinha que mexe com o volume. Nessa lista dá para trocar para **PC inteiro**, **Sem som** ou
   outro aplicativo que esteja com som aberto (🔊 = tocando agora). Ao escolher um monitor, o automático é
   o PC inteiro.
3. Abra a transmissão e conecte a segunda janela como acima. Na linha de cima de quem assiste aparece
   "som sincronizado (espera ... ms)". O botão 🔊 e a barra ao lado mudam o volume, de 0 % a 500 %.
   Quem transmite também pode aumentar o som enviado em **Ganho** (100 % a 500 %), sem mexer no volume do
   PC. Acima de 100 %, dos dois lados, um limitador abaixa só os picos para o som não estourar. O ganho e o
   volume ficam guardados para a próxima vez.
4. Para conferir a sincronia: abra um vídeo com batidas ou alguém falando e veja se o som bate com a imagem
   na janela que assiste. Com o som "só do jogo", notificações e o Discord não vão para quem assiste.

O som de um aplicativo só precisa do Windows 10 versão 2004 ou mais novo; em versões antigas fica só o PC
inteiro. No mesmo PC, o "PC inteiro" já deixa de fora o som do próprio Stream (senão quem assiste no mesmo PC
ouviria eco); use fones se for testar o som do PC inteiro com uma versão antiga do Windows.

Para testar só a captura de som, sem interface: com algo tocando, o exemplo abaixo lista os aplicativos com
som, mostra 5 s do PC inteiro e 5 s de um aplicativo (o número de processo dado ou o primeiro que estiver
tocando) e depois abre e fecha capturas seguidas, como na troca de fonte.

```powershell
cargo run -p stream-audio --example som
```

A janela do Stream não aparece na própria captura: na prévia de um monitor, no lugar dela fica um
retângulo preto (é proposital). Janelas minimizadas não enviam imagem até serem abertas de novo.

### Rodar e recarregar sozinho a cada mudança

```powershell
cargo watch -x run
```

Deixe esse terminal aberto. Sempre que um arquivo `.rs` ou `Cargo.toml` mudar, o `cargo watch` fecha o app,
recompila e abre de novo. Se der erro de compilação, o erro aparece no terminal e o app volta assim que o
código estiver certo. Para parar, `Ctrl+C` no terminal.

## Instalador do Windows

O CI também monta um instalador `.exe` (Inno Setup) a cada envio: na página do pull request, abra **Checks** →
**CI** → **Summary** e baixe **Stream-Windows** em "Artifacts". Ele instala só para o seu usuário (sem pedir
administrador) e cria o atalho no menu Iniciar. Como não tem assinatura digital, o Windows mostra "O Windows
protegeu o computador": clique em **Mais informações** → **Executar assim mesmo**.

## Linux

Pacotes (Ubuntu/Debian; em outras distribuições os nomes são parecidos):

```sh
sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
  gstreamer1.0-plugins-ugly gstreamer1.0-libav gstreamer1.0-pipewire gstreamer1.0-pulseaudio \
  pipewire-bin
# Para compilar: libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libasound2-dev
```

- **X11**: a lista mostra os monitores e as janelas, como no Windows.
- **Wayland**: a lista tem uma opção só, "Tela ou janela"; ao transmitir, o próprio sistema pergunta o que
  compartilhar.
- **Codec**: AV1 e HEVC só com encoder na placa (VA-API da Intel/AMD ou NVENC); H.264 sempre funciona (x264 no
  processador, se a placa não tiver).
- **Som**: "PC inteiro" usa o monitor da saída de som (PulseAudio ou PipeWire); um aplicativo só precisa do
  PipeWire.
- Não dá para esconder a janela do Stream da captura de tela no Linux.

## Mac

O instalador `.dmg` é montado pelo CI a cada envio: na página do pull request, abra **Checks** → **CI** →
**Summary** e baixe **Stream-macOS** em "Artifacts". Funciona no macOS 13 (Ventura) ou mais novo, em Mac
com Apple Silicon ou Intel. O app não é assinado pela Apple: as instruções para abrir mesmo assim e para dar a
permissão de gravação de tela estão no `LEIA-ME.txt` dentro do `.dmg`
([empacotar/macos/LEIA-ME.txt](empacotar/macos/LEIA-ME.txt)).

- **Codec**: H.264 e HEVC na placa de vídeo (VideoToolbox). O Mac não codifica nem decodifica AV1: com um
  Mac na conversa, o Stream escolhe HEVC ou H.264.
- **Som**: do Mac inteiro (menos o próprio Stream) ou de um aplicativo só, pelo ScreenCaptureKit.

Para compilar no próprio Mac: instale o Xcode Command Line Tools (`xcode-select --install`) e o Rust
(<https://rustup.rs>), e rode `cargo run` na pasta do projeto.

## Conferir antes de enviar

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

O CI roda os mesmos comandos em todos os sistemas a cada pull request.

## Plano

O desenvolvimento segue fases, cada uma num branch com pull request para revisão.
A fase 1 fez o esqueleto. A fase 2 fez a captura de monitor e janela no Windows com prévia local e a
codificação H.264 na placa de vídeo. A fase 3 fez a transmissão direta e cifrada entre dois PCs (WebRTC) e o
visualizador com decodificação na placa. A fase 4 trouxe o convite sem IP, o encontro por servidor ou
descentralizado (Nostr), a sala de espera, a identidade e o STUN. A fase 5 trouxe o som: de um aplicativo só
ou do PC inteiro, cifrado na mesma conexão e sincronizado com a imagem. A fase 6 levou o app para o Linux e o
macOS e escolhe sozinha o melhor codec que os dois lados têm (AV1, HEVC ou H.264).
