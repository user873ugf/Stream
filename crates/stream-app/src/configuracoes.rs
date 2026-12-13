//! Tela "Configurações": nome, identidade, modo de encontro (servidor ou descentralizado),
//! STUN, o que aparece na captura de tela (o próprio app e a borda amarela) e pessoas conhecidas.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui;
use stream_net::encontro::Canal;
use stream_net::{PORTA_DO_SERVIDOR, RELAYS_PADRAO, SERVIDOR_PADRAO};

use stream_capture::JanelaNaCaptura;

use crate::perfil::{Modo, Perfil};
use crate::transmitir::Acao;

pub struct Configuracoes {
    perfil: Rc<RefCell<Perfil>>,
    /// Relays em texto, um por linha (editado aqui e salvo ao sair).
    relays: String,
    /// Teste de conexão com o meio de encontro escolhido.
    teste: Option<Result<(Canal, Instant), String>>,
    /// Resultado de esconder a janela da captura (preenchido pela tela inicial).
    pub janela_na_captura: Option<Result<JanelaNaCaptura, String>>,
}

impl Configuracoes {
    pub fn new(perfil: Rc<RefCell<Perfil>>) -> Self {
        let relays = perfil.borrow().configuracoes.relays.join("\n");
        Self {
            perfil,
            relays,
            teste: None,
            janela_na_captura: None,
        }
    }

    fn salvar(&mut self) {
        let mut perfil = self.perfil.borrow_mut();
        perfil.configuracoes.relays = self
            .relays
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        perfil.salvar_configuracoes();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Acao {
        let mut acao = Acao::Nenhuma;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(6.0);
            if ui.button("← Voltar").clicked() {
                acao = Acao::Voltar;
            }
            ui.add_space(6.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_max_width(720.0);
                self.conteudo(ui);
            });
        });
        if matches!(acao, Acao::Voltar) {
            self.salvar();
        }
        acao
    }

    fn conteudo(&mut self, ui: &mut egui::Ui) {
        ui.heading("Configurações");
        if let Some(aviso) = &self.perfil.borrow().aviso {
            ui.colored_label(ui.visuals().warn_fg_color, aviso);
        }
        ui.add_space(10.0);

        ui.strong("Você");
        let resumo = self.perfil.borrow().identidade.resumo();
        {
            let mut perfil = self.perfil.borrow_mut();
            ui.horizontal(|ui| {
                ui.label("Seu nome:");
                ui.add(
                    egui::TextEdit::singleline(&mut perfil.configuracoes.nome)
                        .desired_width(220.0)
                        .char_limit(40),
                );
            });
        }
        ui.horizontal(|ui| {
            ui.label("Sua identidade:");
            ui.monospace(&resumo);
        })
        .response
        .on_hover_text(
            "Criada neste PC na primeira vez que o app abriu. Quem assiste ou transmite com \
             você vê esse código e o app lembra dele: se um dia aparecer o seu nome com outra \
             identidade, o app avisa.",
        );
        ui.add_space(14.0);

        self.modo_de_encontro(ui);
        ui.add_space(14.0);

        ui.strong("Conexão direta");
        {
            let mut perfil = self.perfil.borrow_mut();
            ui.checkbox(
                &mut perfil.configuracoes.usar_stun,
                "Usar STUN público (Google e Cloudflare) para conectar com quem está em outra rede",
            );
        }
        ui.weak(
            "O STUN só diz ao seu PC qual é o seu endereço na internet; o vídeo continua indo \
             direto e cifrado. Em algumas redes (4G e de empresas, com NAT simétrico) a conexão \
             direta não abre, e este app ainda não usa relay (TURN).",
        );
        ui.add_space(14.0);

        self.captura_de_tela(ui);
        ui.add_space(14.0);

        self.conhecidos(ui);
    }

    fn modo_de_encontro(&mut self, ui: &mut egui::Ui) {
        ui.strong("Modo de encontro");
        ui.weak(
            "Como quem assiste acha você pelo convite, sem ver o seu IP. Quem transmite e quem \
             assiste precisam usar o mesmo modo. Em todos, o meio só repassa mensagens cifradas \
             com a chave do convite; o vídeo vai direto de um PC para o outro.",
        );
        ui.add_space(4.0);
        let mut mudou = false;
        let mut perfil = self.perfil.borrow_mut();
        let modo = &mut perfil.configuracoes.modo;
        mudou |= ui
            .radio_value(
                modo,
                Modo::Descentralizado,
                "Descentralizado (relays Nostr públicos)",
            )
            .on_hover_text("Funciona sem nenhum servidor do Stream. Recomendado.")
            .changed();
        let tem_padrao = !SERVIDOR_PADRAO.is_empty();
        mudou |= ui
            .add_enabled(
                tem_padrao,
                egui::RadioButton::new(*modo == Modo::ServidorPadrao, "Servidor padrão do Stream"),
            )
            .on_disabled_hover_text("Ainda não há um servidor público do Stream hospedado.")
            .clicked()
            && {
                *modo = Modo::ServidorPadrao;
                true
            };
        mudou |= ui
            .radio_value(modo, Modo::ServidorProprio, "Servidor próprio")
            .changed();
        let modo = *modo;

        ui.indent("detalhes_do_modo", |ui| match modo {
            Modo::Descentralizado => {
                ui.label("Relays (um por linha):");
                mudou |= ui
                    .add(
                        egui::TextEdit::multiline(&mut self.relays)
                            .desired_rows(4)
                            .desired_width(420.0)
                            .font(egui::TextStyle::Monospace),
                    )
                    .changed();
                if ui.small_button("Voltar aos relays padrão").clicked() {
                    self.relays = RELAYS_PADRAO.join("\n");
                    mudou = true;
                }
            }
            Modo::ServidorPadrao => {
                ui.label(format!("Endereço: {SERVIDOR_PADRAO}"));
            }
            Modo::ServidorProprio => {
                ui.horizontal(|ui| {
                    ui.label("Endereço:");
                    mudou |= ui
                        .add(
                            egui::TextEdit::singleline(&mut perfil.configuracoes.servidor_proprio)
                                .desired_width(300.0)
                                .hint_text(format!("ex.: meu-servidor.com:{PORTA_DO_SERVIDOR}")),
                        )
                        .changed();
                });
                ui.weak(format!(
                    "Aceita host:porta (vira ws://), ws://... ou wss://... Para testar no mesmo \
                     PC: rode `cargo run -p stream-signal` e use 127.0.0.1:{PORTA_DO_SERVIDOR}."
                ));
            }
        });
        drop(perfil);
        if mudou {
            self.teste = None;
        }

        ui.horizontal(|ui| {
            if ui.button("Testar conexão").clicked() {
                self.salvar();
                let encontro = self.perfil.borrow().configuracoes.encontro();
                let sala = "00".repeat(32);
                self.teste = Some(
                    Canal::abrir(&encontro, &sala)
                        .map(|canal| (canal, Instant::now()))
                        .map_err(|e| e.to_string()),
                );
            }
            if let Some(Err(erro)) = &self.teste {
                ui.colored_label(ui.visuals().warn_fg_color, format!("Falhou: {erro}."));
            }
            if let Some(Ok((canal, inicio))) = &self.teste {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                let situacao = canal.situacao();
                if situacao.conectados > 0 {
                    ui.label(if situacao.total > 1 {
                        format!(
                            "Conectado a {} de {} relays.",
                            situacao.conectados, situacao.total
                        )
                    } else {
                        "Conectado ao servidor.".to_string()
                    });
                } else if let Some(erro) = situacao.erro {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("Falhou: {erro}."));
                } else if inicio.elapsed() < Duration::from_secs(15) {
                    ui.weak("Conectando…");
                } else {
                    ui.colored_label(ui.visuals().warn_fg_color, "Sem resposta.");
                }
            }
        });
    }

    fn captura_de_tela(&mut self, ui: &mut egui::Ui) {
        ui.strong("Captura de tela");
        let mut mudou = false;
        {
            let mut perfil = self.perfil.borrow_mut();
            mudou |= ui
                .checkbox(
                    &mut perfil.configuracoes.esconder_da_captura,
                    "Esconder o Stream da captura de tela",
                )
                .changed();
        }
        ui.weak(
            "A janela do Stream some da transmissão e de outros programas que capturam a tela \
             (OBS, Discord, prints): no lugar dela aparece o que está atrás. Vale na hora. \
             Desligado, quem assiste vê o Stream, e a prévia de um monitor mostra a prévia \
             dentro dela.",
        );
        if cfg!(target_os = "macos") {
            ui.weak(
                "No Mac, a transmissão do Stream nunca mostra o Stream. Nos outros programas                  depende da versão do macOS: a partir do macOS 15 alguns (como o OBS) podem                  continuar vendo a janela.",
            );
        }
        match &self.janela_na_captura {
            Some(Ok(JanelaNaCaptura::Preta)) => {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Este Windows é anterior à versão 2004: no lugar do Stream aparece um \
                     retângulo preto.",
                );
            }
            Some(Err(erro)) => {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("Não deu para mudar: {erro}."),
                );
            }
            Some(Ok(JanelaNaCaptura::Visivel))
                if self.perfil.borrow().configuracoes.esconder_da_captura =>
            {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Este sistema não deixa esconder uma janela da captura de tela: se você \
                     transmitir o monitor inteiro, o Stream aparece. Prefira transmitir uma \
                     janela.",
                );
            }
            _ => {}
        }
        ui.add_space(6.0);
        // A borda amarela é coisa do Windows.
        if !cfg!(windows) {
            if mudou {
                self.salvar();
            }
            return;
        }

        let pode_tirar = stream_capture::borda_pode_ser_desligada();
        {
            let mut perfil = self.perfil.borrow_mut();
            mudou |= ui
                .checkbox(
                    &mut perfil.configuracoes.mostrar_borda,
                    "Mostrar borda amarela durante a transmissão",
                )
                .changed();
        }
        ui.weak(
            "É o Windows que desenha essa borda, só na sua tela, para lembrar o que está sendo \
             transmitido; quem assiste não a vê. Dá só para ligar ou desligar: o Windows não deixa \
             mudar a cor nem a espessura. Vale na próxima vez que escolher o que transmitir.",
        );
        if !pode_tirar && !self.perfil.borrow().configuracoes.mostrar_borda {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Este Windows não deixa desligar a borda: isso só existe no Windows 11. No \
                 Windows 10 ela continua aparecendo.",
            );
        }
        if mudou {
            self.salvar();
        }
    }

    fn conhecidos(&mut self, ui: &mut egui::Ui) {
        ui.strong("Pessoas conhecidas");
        let conhecidos = self.perfil.borrow().conhecidos.clone();
        if conhecidos.is_empty() {
            ui.weak("Ninguém ainda. Quem você aceitar ou assistir aparece aqui.");
            return;
        }
        ui.weak(
            "O app lembra a identidade de quem você já aceitou ou assistiu, e avisa se alguém \
             aparecer com o mesmo nome e outra identidade.",
        );
        let mut esquecer = None;
        for c in &conhecidos {
            ui.horizontal(|ui| {
                ui.label(format!("• {}", c.nome));
                ui.monospace(&c.resumo);
                if ui.small_button("Esquecer").clicked() {
                    esquecer = Some(c.identidade.clone());
                }
            });
        }
        if let Some(identidade) = esquecer {
            self.perfil.borrow_mut().esquecer(&identidade);
        }
    }
}
