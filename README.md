# Stream

App desktop nativo, em Rust, para transmitir a tela para até 3 amigos por conexão P2P direta e cifrada.
Roda em Windows 10/11, macOS 10.15+ e Linux (Wayland ou X11).

## Estrutura

| Pasta | O que tem |
| --- | --- |
| `crates/stream-app` | O app com interface (egui sobre wgpu). Gera o executável `stream`. |
| `crates/stream-core` | Partes comuns sem interface. Captura, codificação e rede entram aqui nas próximas fases. |
| `.github/workflows/ci.yml` | CI: formatação, clippy, testes e build em Windows, Linux (x86_64 e ARM64) e macOS (Apple Silicon e Intel). |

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

### Rodar e recarregar sozinho a cada mudança

```powershell
cargo watch -x run
```

Deixe esse terminal aberto. Sempre que um arquivo `.rs` ou `Cargo.toml` mudar, o `cargo watch` fecha o app,
recompila e abre de novo. Se der erro de compilação, o erro aparece no terminal e o app volta assim que o
código estiver certo. Para parar, `Ctrl+C` no terminal.

## Conferir antes de enviar

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

O CI roda os mesmos comandos em todos os sistemas a cada pull request.

## Plano

O desenvolvimento segue fases, cada uma num branch com pull request para revisão.
A fase 1 começa com este esqueleto; depois vêm o servidor de sinalização e a conexão P2P (str0m) com vídeo de teste.
