# Convenções do projeto

- App desktop nativo em Rust (egui/eframe sobre wgpu). Sem Electron, sem webview.
- Interface, mensagens de commit e documentação em português do Brasil.
- Cada fase em um branch próprio com pull request para revisão; uma mudança = um commit.
- Workspace Cargo em `crates/`: `stream-app` (interface) e `stream-core` (lógica sem interface).
- `unsafe` proibido no workspace (`unsafe_code = "forbid"`); quando os módulos de captura precisarem,
  liberar só no crate de captura, com comentário explicando.
- Antes de commitar: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- O usuário testa com `cargo watch -x run` no Windows; Linux e macOS são conferidos pelo CI.
