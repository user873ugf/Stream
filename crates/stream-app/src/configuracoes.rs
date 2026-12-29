//! Tela Configurações: uma coluna de categorias à esquerda e as opções da escolhida.
//!
//! Cada mudança vale e é gravada na hora.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
    pos2, vec2,
};
use stream_audio::Pronto as SomPronto;
use stream_capture::JanelaNaCaptura;
use stream_core::{VERSION, resumo_do_sistema};
use stream_net::encontro::Canal;
use stream_net::{ErroRede, PORTA_DO_SERVIDOR, RELAYS_PADRAO, SERVIDOR_PADRAO};
use stream_tema::{Pronto as TemaPronto, Tela};

use crate::arquivos;
use crate::editor::escolher_cor;
use crate::erros;
use crate::overlays::{Overlays, Quadro, Qual, posicao};
use crate::perfil::{Canto, CorDoIcone, Modo, Overlay, Perfil};
use crate::sons::{self, Aviso, Escolha, Tocador};
use crate::temas::{self, Aberto};
use crate::textos::{Idioma, T, definir_idioma, t, tf};
use crate::transmissor::Transmissor;
use crate::transmitir::organizacao;
use crate::visual::componentes::{self as c, Botao, Cara};
use crate::visual::icones::Icone;
use crate::visual::{atual, caixa, cor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aba {
    Perfil,
    Aparencia,
    Organizacao,
    Sons,
    Idioma,
    Encontro,
    Conexao,
    Captura,
    Pessoas,
    Overlays,
    Sobre,
}

const ABAS: [(Aba, T, Icone); 11] = [
    (Aba::Perfil, T::AbaPerfil, Icone::Pessoa),
    (Aba::Aparencia, T::AbaAparencia, Icone::Paleta),
    (Aba::Organizacao, T::Organizacao, Icone::Organizar),
    (Aba::Sons, T::AbaSons, Icone::Sino),
    (Aba::Idioma, T::AbaIdioma, Icone::Globo),
    (Aba::Encontro, T::AbaEncontro, Icone::Pessoas),
    (Aba::Conexao, T::AbaConexao, Icone::Raio),
    (Aba::Captura, T::AbaCaptura, Icone::Tv),
    (Aba::Pessoas, T::AbaPessoas, Icone::Estrela),
    (Aba::Overlays, T::AbaOverlays, Icone::Camadas),
    (Aba::Sobre, T::AbaSobre, Icone::Info),
];

/// O que só o app pode fazer por esta tela.
pub enum Pedido {
    /// Usar um tema.
    Tema(String),
    /// Abrir o editor com o tema em uso.
    Editor,
}

pub struct Configuracoes {
    perfil: Rc<RefCell<Perfil>>,
    aba: Aba,
    /// Relays em texto, um por linha.
    relays: String,
    /// Teste de conexão com o meio de encontro escolhido.
    teste: Option<Result<(Canal, Instant), ErroRede>>,
    /// Resultado de esconder a janela da captura (preenchido pelo app).
    pub janela_na_captura: Option<Result<JanelaNaCaptura, String>>,
    pub pedido: Option<Pedido>,
    /// Escolha de arquivo de som em andamento, e para qual aviso.
    arquivo_de_som: Option<(Aviso, arquivos::Pedido)>,
    erro_do_som: Option<(Aviso, T)>,
    temas: Option<Vec<(String, String)>>,
    qual_overlay: Qual,
}

impl Configuracoes {
    pub fn nova(perfil: Rc<RefCell<Perfil>>) -> Self {
        let relays = perfil.borrow().configuracoes.relays.join("\n");
        Self {
            perfil,
            aba: Aba::Perfil,
            relays,
            teste: None,
            janela_na_captura: None,
            pedido: None,
            arquivo_de_som: None,
            erro_do_som: None,
            temas: None,
            qual_overlay: Qual::Quem,
        }
    }

    fn salvar(&self) {
        self.perfil.borrow_mut().salvar_configuracoes();
    }

    /// Desenha a tela. Devolve `true` se a pessoa clicou em voltar.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        motor: &mut Transmissor,
        tocador: &mut Tocador,
        overlays: &mut Overlays,
    ) -> bool {
        let area = ui.max_rect();
        let v = atual();
        let estreita = area.width() < 700.0;
        let largura = if estreita {
            64.0
        } else {
            v.e.largura_da_coluna.max(200.0)
        };
        let margem = if estreita { 10.0 } else { 28.0 };
        let a_direita = v.e.lado_da_coluna == stream_tema::Lado::Direita;
        let mut coluna = area.shrink2(vec2(margem, 0.0));
        let mut corpo = coluna;
        if a_direita {
            coluna.min.x = coluna.right() - largura;
            corpo.max.x = coluna.left() - 16.0;
        } else {
            coluna.max.x = coluna.left() + largura;
            corpo.min.x = coluna.right() + 16.0;
        }
        corpo.min.y += 8.0;
        corpo.max.y -= margem;
        coluna.min.y += 8.0;
        coluna.max.y -= margem;
        let mut voltar = false;
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("abas")
                .max_rect(coluna)
                .layout(Layout::top_down(Align::Min)),
        );
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut filho, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                voltar = Botao::icone(Icone::Voltar, t(T::Voltar))
                    .cara(Cara::Leve)
                    .mostrar(ui)
                    .clicked();
                ui.add_space(6.0);
                for (aba, nome, icone) in ABAS {
                    let largura = ui.available_width();
                    let botao = if estreita {
                        Botao::icone(icone, t(nome))
                    } else {
                        Botao::novo(t(nome)).com_icone(icone).a_esquerda()
                    };
                    if botao
                        .cara(Cara::Leve)
                        .selecionado(self.aba == aba)
                        .minimo(vec2(largura, 36.0))
                        .mostrar(ui)
                        .clicked()
                    {
                        self.aba = aba;
                    }
                }
            });
        caixa(ui.painter(), corpo, &v.e.panel, &v);
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt(("aba", self.aba as u8))
                .max_rect(corpo - Margin::symmetric(24, 18))
                .layout(Layout::top_down(Align::Min)),
        );
        filho.set_clip_rect(corpo.shrink(2.0));
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut filho, |ui| {
                ui.set_max_width(ui.available_width().min(620.0));
                ui.spacing_mut().item_spacing.y = 8.0;
                let titulo = ABAS
                    .iter()
                    .find(|(a, ..)| *a == self.aba)
                    .map_or(T::Configuracoes, |(_, nome, _)| *nome);
                c::titulo(ui, t(titulo));
                if let Some(aviso) = self.perfil.borrow().aviso.as_ref() {
                    c::alerta(ui, &aviso.texto());
                }
                ui.add_space(6.0);
                match self.aba {
                    Aba::Perfil => self.voce(ui),
                    Aba::Aparencia => self.aparencia(ui),
                    Aba::Organizacao => self.organizacao(ui),
                    Aba::Sons => self.sons(ui, motor, tocador),
                    Aba::Idioma => self.idioma(ui),
                    Aba::Encontro => self.encontro(ui),
                    Aba::Conexao => self.conexao(ui),
                    Aba::Captura => self.captura(ui),
                    Aba::Pessoas => self.pessoas(ui),
                    Aba::Overlays => self.overlays(ui, overlays),
                    Aba::Sobre => sobre(ui),
                }
            });
        voltar
    }

    fn voce(&mut self, ui: &mut Ui) {
        let mut perfil = self.perfil.borrow_mut();
        let mut gravar = false;
        c::linha(ui, t(T::SeuNome), t(T::SeuNomeExplica), |ui| {
            let campo = ui.add(
                egui::TextEdit::singleline(&mut perfil.configuracoes.nome)
                    .desired_width(220.0)
                    .margin(Margin::symmetric(12, 8))
                    .char_limit(40),
            );
            if campo.lost_focus() {
                let limpo = stream_net::limpar_nome(&perfil.configuracoes.nome);
                perfil.configuracoes.nome = limpo;
                gravar = true;
            }
        });
        let resumo = perfil.identidade.resumo();
        c::linha(ui, t(T::SuaIdentidade), t(T::SuaIdentidadeExplica), |ui| {
            let v = atual();
            c::numa_linha(ui, &resumo, &v.e.text, v.e.text.tamanho, v.texto());
        });
        if gravar {
            perfil.salvar_configuracoes();
        }
    }

    fn aparencia(&mut self, ui: &mut Ui) {
        let em_uso = self.perfil.borrow().configuracoes.tema.clone();
        c::apoio(ui, t(T::TemasProntos));
        ui.horizontal_wrapped(|ui| {
            for p in TemaPronto::TODOS {
                if amostra(ui, &Aberto::pronto(p), t(nome_do_tema(p)), em_uso == p.id()) {
                    self.pedido = Some(Pedido::Tema(p.id().into()));
                }
            }
        });
        let salvos = self.temas.get_or_insert_with(temas::salvos).clone();
        if !salvos.is_empty() {
            ui.add_space(8.0);
            c::apoio(ui, t(T::SeusTemas));
            for (id, nome) in &salvos {
                ui.horizontal(|ui| {
                    let v = atual();
                    c::icone(
                        ui,
                        if em_uso == *id {
                            Icone::Certo
                        } else {
                            Icone::Paleta
                        },
                        16.0,
                        v.apagado(),
                    );
                    c::numa_linha(ui, nome, &v.e.text, v.e.text.tamanho, v.texto());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Botao::icone(Icone::Limpar, t(T::Apagar))
                            .cara(Cara::Leve)
                            .mostrar(ui)
                            .clicked()
                        {
                            temas::apagar(id);
                            self.temas = None;
                            if em_uso == *id {
                                self.pedido = Some(Pedido::Tema("escuro".into()));
                            }
                        }
                        if em_uso != *id && c::botao(ui, t(T::Usar)).clicked() {
                            self.pedido = Some(Pedido::Tema(id.clone()));
                        }
                    });
                });
            }
        }
        ui.add_space(10.0);
        c::linha(ui, t(T::Personalizar), t(T::PersonalizarExplica), |ui| {
            if Botao::novo(t(T::AbrirEditor))
                .com_icone(Icone::Paleta)
                .cara(Cara::Primario)
                .mostrar(ui)
                .clicked()
            {
                self.pedido = Some(Pedido::Editor);
                // Ao voltar, a lista pode ter um tema novo.
                self.temas = None;
            }
        });
        c::apoio(ui, t(T::TemaDeSocorro));
        // No macOS quem pinta o ícone é o sistema.
        if !cfg!(target_os = "macos") {
            self.cor_do_icone(ui);
        }
    }

    fn cor_do_icone(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        c::texto(ui, t(T::CorDoIcone));
        c::apoio(ui, t(T::CorDoIconeExplica));
        let mudou = c::opcoes(
            ui,
            &mut self.perfil.borrow_mut().configuracoes.cor_do_icone,
            &[
                (CorDoIcone::Automatica, t(T::Automatico).to_string()),
                (CorDoIcone::Branca, t(T::IconeBranco).into()),
                (CorDoIcone::Preta, t(T::IconePreto).into()),
            ],
        );
        if mudou {
            self.salvar();
        }
    }

    fn organizacao(&mut self, ui: &mut Ui) {
        let mut o = self.perfil.borrow().configuracoes.organizacao;
        organizacao(ui, &mut o);
        let mut perfil = self.perfil.borrow_mut();
        if perfil.configuracoes.organizacao != o {
            perfil.configuracoes.organizacao = o;
            perfil.salvar_configuracoes();
        }
    }

    fn sons(&mut self, ui: &mut Ui, motor: &Transmissor, tocador: &mut Tocador) {
        let mut novos = self.perfil.borrow().configuracoes.sons.clone();
        c::linha(ui, t(T::SonsLigados), t(T::SonsExplica), |ui| {
            c::interruptor(ui, &mut novos.ligados, t(T::SonsLigados));
        });
        if motor.som_inclui_o_stream() {
            c::alerta(ui, t(T::SonsCalados));
        }
        c::linha(ui, t(T::Volume), "", |ui| {
            let mut volume = f32::from(novos.volume);
            ui.allocate_ui(vec2(260.0, 30.0), |ui| {
                if c::deslizador(ui, &mut volume, 0.0..=100.0, 5.0, " %").changed() {
                    novos.volume = volume as u8;
                }
            });
        });
        if let Some((aviso, pedido)) = &self.arquivo_de_som
            && let Some(resposta) = pedido.pronto()
        {
            let aviso = *aviso;
            self.arquivo_de_som = None;
            self.erro_do_som = None;
            if let Some(escolhido) = resposta {
                match escolhido.dados {
                    None => self.erro_do_som = Some((aviso, T::SomGrande)),
                    Some(dados) => match tocador.guardar_arquivo(aviso, dados) {
                        Ok(()) => {
                            novos.escolhas.insert(
                                aviso,
                                Escolha::Arquivo(temas::nome_limpo(&escolhido.nome)),
                            );
                            tocador.ouvir(&novos, aviso);
                        }
                        Err(e) => self.erro_do_som = Some((aviso, sons::texto_do_erro(e))),
                    },
                }
            }
        }
        for aviso in Aviso::TODOS {
            let escolha = novos.escolha(aviso);
            let valor = match &escolha {
                Escolha::Nenhum => t(T::SemSom).to_string(),
                Escolha::Pronto(id) => {
                    SomPronto::de_id(id).map_or(id.clone(), |p| t(sons::nome_do_pronto(p)).into())
                }
                Escolha::Arquivo(nome) => nome.clone(),
            };
            c::linha(ui, t(aviso.nome()), "", |ui| {
                if Botao::icone(Icone::Play, t(T::Ouvir))
                    .cara(Cara::Leve)
                    .ativo(escolha != Escolha::Nenhum)
                    .minimo(vec2(36.0, 48.0))
                    .mostrar(ui)
                    .clicked()
                {
                    tocador.ouvir(&novos, aviso);
                }
                let mut nova = None;
                c::seletor(ui, t(T::Som), &valor, 200.0, |ui| {
                    for p in SomPronto::TODOS {
                        let marcado = escolha == Escolha::Pronto(p.id().into());
                        if c::item(ui, t(sons::nome_do_pronto(p)), marcado).clicked() {
                            nova = Some(Escolha::Pronto(p.id().into()));
                        }
                    }
                    if c::item(ui, t(T::SemSom), escolha == Escolha::Nenhum).clicked() {
                        nova = Some(Escolha::Nenhum);
                    }
                    if c::item(
                        ui,
                        t(T::EscolherArquivo),
                        matches!(escolha, Escolha::Arquivo(_)),
                    )
                    .clicked()
                    {
                        self.arquivo_de_som = Some((
                            aviso,
                            arquivos::Pedido::abrir(
                                ui.ctx(),
                                t(T::Som),
                                &["wav", "mp3", "ogg"],
                                stream_audio::MAXIMO_BYTES,
                            ),
                        ));
                    }
                });
                if let Some(nova) = nova {
                    let tocar = nova != Escolha::Nenhum;
                    novos.escolhas.insert(aviso, nova);
                    if tocar {
                        tocador.ouvir(&novos, aviso);
                    }
                }
            });
            if let Some((qual, erro)) = self.erro_do_som
                && qual == aviso
            {
                c::alerta(ui, t(erro));
            }
        }
        c::apoio(ui, t(T::SomProprioExplica));
        let mut perfil = self.perfil.borrow_mut();
        if perfil.configuracoes.sons != novos {
            perfil.configuracoes.sons = novos;
            perfil.salvar_configuracoes();
        }
    }

    fn idioma(&mut self, ui: &mut Ui) {
        let antes = self.perfil.borrow().configuracoes.idioma;
        let mut escolhido = antes;
        let automatico = format!("{} ({})", t(T::Automatico), Idioma::do_sistema().nome());
        if c::item(ui, &automatico, antes.is_none()).clicked() {
            escolhido = None;
        }
        for idioma in Idioma::TODOS {
            if c::item(ui, idioma.nome(), antes == Some(idioma)).clicked() {
                escolhido = Some(idioma);
            }
        }
        if escolhido != antes {
            self.perfil.borrow_mut().configuracoes.idioma = escolhido;
            definir_idioma(escolhido);
            self.salvar();
        }
    }

    fn encontro(&mut self, ui: &mut Ui) {
        c::apoio(ui, t(T::EncontroExplica));
        ui.add_space(4.0);
        let mut mudou = false;
        let mut gravar = false;
        {
            let mut perfil = self.perfil.borrow_mut();
            let config = &mut perfil.configuracoes;
            let mut opcoes = vec![(Modo::Descentralizado, t(T::ModoDescentralizado).to_string())];
            // Ainda não há servidor público do Stream: a opção só aparece quando houver.
            if !SERVIDOR_PADRAO.is_empty() {
                opcoes.push((Modo::ServidorPadrao, t(T::ModoPadrao).into()));
            }
            opcoes.push((Modo::ServidorProprio, t(T::ModoProprio).into()));
            gravar |= c::opcoes(ui, &mut config.modo, &opcoes);
            mudou |= gravar;
            ui.add_space(4.0);
            match config.modo {
                Modo::Descentralizado => {
                    c::apoio(ui, t(T::ModoDescentralizadoExplica));
                    c::texto(ui, t(T::RelaysUmPorLinha));
                    let campo = ui.add(
                        egui::TextEdit::multiline(&mut self.relays)
                            .desired_rows(4)
                            .desired_width(440.0)
                            .margin(Margin::symmetric(12, 8))
                            .font(egui::TextStyle::Monospace),
                    );
                    mudou |= campo.changed();
                    gravar |= campo.lost_focus();
                    if c::botao(ui, t(T::RelaysPadrao)).clicked() {
                        self.relays = RELAYS_PADRAO.join("\n");
                        mudou = true;
                        gravar = true;
                    }
                    if mudou {
                        config.relays = self
                            .relays
                            .lines()
                            .map(|l| l.trim().to_string())
                            .filter(|l| !l.is_empty())
                            .collect();
                    }
                }
                Modo::ServidorPadrao => {
                    c::apoio(ui, SERVIDOR_PADRAO);
                }
                Modo::ServidorProprio => {
                    c::texto(ui, t(T::EnderecoDoServidor));
                    let campo = ui.add(
                        egui::TextEdit::singleline(&mut config.servidor_proprio)
                            .desired_width(320.0)
                            .margin(Margin::symmetric(12, 8))
                            .hint_text(format!("exemplo.com:{PORTA_DO_SERVIDOR}")),
                    );
                    mudou |= campo.changed();
                    gravar |= campo.lost_focus();
                    c::apoio(ui, t(T::EnderecoExplica));
                }
            }
        }
        if gravar {
            self.salvar();
        }
        if mudou {
            self.teste = None;
        }
        ui.add_space(6.0);
        if c::botao(ui, t(T::TestarConexao)).clicked() {
            self.salvar();
            let encontro = self.perfil.borrow().configuracoes.encontro();
            let sala = "00".repeat(32);
            self.teste = Some(Canal::abrir(&encontro, &sala).map(|canal| (canal, Instant::now())));
        }
        let v = atual();
        match &self.teste {
            None => {}
            Some(Err(erro)) => {
                c::alerta(ui, &format!("{} {}", erros::titulo(erro), erro.detalhe));
            }
            Some(Ok((canal, inicio))) => {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                let situacao = canal.situacao();
                if situacao.conectados > 0 {
                    c::letreiro(
                        ui,
                        &tf(
                            T::TesteCerto,
                            &[("n", &situacao.conectados), ("total", &situacao.total)],
                        ),
                        &v.e.text,
                        v.e.text.tamanho,
                        v.certo(),
                    );
                } else if let Some(erro) = situacao.erro {
                    c::alerta(ui, &tf(T::TesteFalhou, &[("erro", &erro)]));
                } else if inicio.elapsed() < Duration::from_secs(15) {
                    c::apoio(ui, t(T::Conectando));
                } else {
                    c::alerta(ui, t(T::SemRespostaDoTeste));
                }
            }
        }
    }

    fn conexao(&mut self, ui: &mut Ui) {
        let mut perfil = self.perfil.borrow_mut();
        let config = &mut perfil.configuracoes;
        let mut mudou = false;
        c::linha(ui, t(T::UsarStun), t(T::StunExplica), |ui| {
            mudou |= c::interruptor(ui, &mut config.usar_stun, t(T::UsarStun)).changed();
        });
        c::linha(ui, t(T::AbrirPorta), t(T::AbrirPortaExplica), |ui| {
            mudou |= c::interruptor(ui, &mut config.abrir_porta, t(T::AbrirPorta)).changed();
        });
        if mudou {
            perfil.salvar_configuracoes();
        }
    }

    fn captura(&mut self, ui: &mut Ui) {
        let mut mudou = false;
        let mut perfil = self.perfil.borrow_mut();
        let config = &mut perfil.configuracoes;
        c::linha(ui, t(T::PreviaPrivada), t(T::PreviaPrivadaExplica), |ui| {
            mudou |= c::interruptor(ui, &mut config.previa_privada, t(T::PreviaPrivada)).changed();
        });
        c::linha(ui, t(T::EsconderStream), t(T::EsconderExplica), |ui| {
            mudou |=
                c::interruptor(ui, &mut config.esconder_da_captura, t(T::EsconderStream)).changed();
        });
        if cfg!(target_os = "macos") {
            c::apoio(ui, t(T::EsconderNoMac));
        }
        match &self.janela_na_captura {
            Some(Ok(JanelaNaCaptura::Preta)) => {
                c::alerta(ui, t(T::EsconderPreta));
            }
            Some(Err(erro)) => {
                c::alerta(ui, &tf(T::EsconderFalhou, &[("erro", erro)]));
            }
            Some(Ok(JanelaNaCaptura::Visivel)) if config.esconder_da_captura => {
                c::alerta(ui, t(T::EsconderNaoDa));
            }
            _ => {}
        }
        // A borda amarela é coisa do Windows.
        if cfg!(windows) {
            c::linha(ui, t(T::MostrarBorda), t(T::BordaExplica), |ui| {
                mudou |=
                    c::interruptor(ui, &mut config.mostrar_borda, t(T::MostrarBorda)).changed();
            });
            if !config.mostrar_borda && !stream_capture::borda_pode_ser_desligada() {
                c::alerta(ui, t(T::BordaNaoDa));
            }
        }
        if mudou {
            perfil.salvar_configuracoes();
        }
    }

    fn pessoas(&mut self, ui: &mut Ui) {
        let conhecidos = self.perfil.borrow().conhecidos.clone();
        if conhecidos.is_empty() {
            c::apoio(ui, t(T::NinguemConhecido));
            return;
        }
        c::apoio(ui, t(T::PessoasExplica));
        let v = atual();
        let mut esquecer = None;
        for pessoa in &conhecidos {
            ui.horizontal(|ui| {
                c::icone(ui, Icone::Pessoa, 16.0, v.apagado());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if c::botao(ui, t(T::Esquecer)).clicked() {
                        esquecer = Some(pessoa.identidade.clone());
                    }
                    c::numa_linha(ui, &pessoa.resumo, &v.e.text, v.e.text.tamanho, v.apagado());
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        c::numa_linha(ui, &pessoa.nome, &v.e.text, v.e.text.tamanho, v.texto());
                    });
                });
            });
        }
        if let Some(identidade) = esquecer {
            self.perfil.borrow_mut().esquecer(&identidade);
        }
    }

    fn overlays(&mut self, ui: &mut Ui, overlays: &mut Overlays) {
        let mut novos = self.perfil.borrow().configuracoes.overlays.clone();
        c::linha(ui, t(T::OverlaysLigados), t(T::OverlaysExplica), |ui| {
            c::interruptor(ui, &mut novos.ligados, t(T::OverlaysLigados));
        });
        if overlays.sem_suporte() {
            c::alerta(ui, t(T::OverlaysSemSuporte));
        }
        if cfg!(target_os = "linux") {
            c::apoio(ui, t(T::OverlaysNaCaptura));
        }
        previa_dos_overlays(ui, &novos);
        c::linha(ui, t(T::AtalhoDosOverlays), t(T::AtalhoExplica), |ui| {
            c::interruptor(ui, &mut novos.atalho, t(T::AtalhoDosOverlays));
        });
        if novos.ligados && novos.atalho && overlays.sem_atalho() {
            c::apoio(ui, t(T::SemAtalho));
        }
        if overlays.escondidos && c::botao(ui, t(T::MostrarOverlays)).clicked() {
            overlays.escondidos = false;
        }
        ui.add_space(4.0);
        c::opcoes(
            ui,
            &mut self.qual_overlay,
            &Qual::TODOS.map(|q| (q, t(q.nome()).to_string())),
        );
        ui.add_space(4.0);
        let qual = self.qual_overlay;
        um_overlay(ui, qual, qual.configuracao_mut(&mut novos));
        let mut perfil = self.perfil.borrow_mut();
        if perfil.configuracoes.overlays != novos {
            perfil.configuracoes.overlays = novos;
            perfil.salvar_configuracoes();
        }
    }
}

const CANTOS: [(Canto, T); 6] = [
    (Canto::CimaEsquerda, T::CantoCimaEsquerda),
    (Canto::CimaMeio, T::CantoCimaMeio),
    (Canto::CimaDireita, T::CantoCimaDireita),
    (Canto::BaixoEsquerda, T::CantoBaixoEsquerda),
    (Canto::BaixoMeio, T::CantoBaixoMeio),
    (Canto::BaixoDireita, T::CantoBaixoDireita),
];

/// As opções de um overlay.
fn um_overlay(ui: &mut Ui, qual: Qual, o: &mut Overlay) {
    c::linha(ui, t(T::MostrarEste), "", |ui| {
        c::interruptor(ui, &mut o.ligado, t(T::MostrarEste));
    });
    c::linha(ui, t(T::Posicao), "", |ui| {
        let nome = CANTOS
            .iter()
            .find(|(canto, _)| *canto == o.canto)
            .map_or(T::Posicao, |(_, n)| *n);
        c::seletor(ui, t(T::Posicao), t(nome), 210.0, |ui| {
            for (canto, nome) in CANTOS {
                if c::item(ui, t(nome), canto == o.canto).clicked() {
                    o.canto = canto;
                }
            }
        });
    });
    let numero = |ui: &mut Ui,
                  nome: T,
                  valor: &mut u8,
                  faixa: std::ops::RangeInclusive<f32>,
                  sufixo: &str| {
        c::linha(ui, t(nome), "", |ui| {
            ui.allocate_ui(vec2(260.0, 30.0), |ui| {
                let mut v = f32::from(*valor);
                if c::deslizador(ui, &mut v, faixa, 1.0, sufixo).changed() {
                    *valor = v as u8;
                }
            });
        });
    };
    numero(ui, T::TamanhoDaLetra, &mut o.tamanho, 10.0..=32.0, " px");
    numero(ui, T::OpacidadeDoFundo, &mut o.opacidade, 0.0..=100.0, " %");
    c::linha(ui, t(T::CorDoTexto), t(T::VazioSegueOTema), |ui| {
        cor_ou_tema(ui, "texto", &mut o.cor_do_texto);
    });
    c::linha(ui, t(T::CorDoFundo), t(T::VazioSegueOTema), |ui| {
        cor_ou_tema(ui, "fundo", &mut o.cor_do_fundo);
    });
    c::linha(ui, t(T::Fonte), "", |ui| {
        let valor = if o.fonte.is_empty() {
            t(T::DoTema).to_string()
        } else {
            o.fonte.clone()
        };
        c::seletor(ui, t(T::Fonte), &valor, 210.0, |ui| {
            if c::item(ui, t(T::DoTema), o.fonte.is_empty()).clicked() {
                o.fonte.clear();
            }
            for familia in stream_tema::familias() {
                if c::item(ui, familia, o.fonte == familia).clicked() {
                    o.fonte = familia.into();
                }
            }
        });
    });
    // Os avisos sempre somem sozinhos.
    if qual == Qual::Avisos {
        o.segundos = o.segundos.max(2);
        numero(ui, T::SegundosNaTela, &mut o.segundos, 2.0..=30.0, " s");
    } else {
        let mut sempre = o.segundos == 0;
        c::linha(ui, t(T::SempreVisivel), t(T::SempreVisivelExplica), |ui| {
            if c::interruptor(ui, &mut sempre, t(T::SempreVisivel)).changed() {
                o.segundos = if sempre { 0 } else { 5 };
            }
        });
        if !sempre {
            numero(ui, T::SegundosNaTela, &mut o.segundos, 1.0..=30.0, " s");
        }
    }
}

fn cor_ou_tema(ui: &mut Ui, nome: &str, valor: &mut String) {
    if !valor.is_empty()
        && Botao::icone(Icone::Desfazer, t(T::DoTema))
            .cara(Cara::Leve)
            .mostrar(ui)
            .clicked()
    {
        valor.clear();
    }
    let v = atual();
    let agora = stream_tema::Cor::ler(valor).unwrap_or(if nome == "texto" {
        v.e.heading.cor
    } else {
        v.painel()
    });
    if let Some(nova) = escolher_cor(ui, nome, agora, false) {
        *valor = nova.escrever();
    }
}

/// Uma tela pequena com os overlays ligados, com conteúdo de exemplo.
fn previa_dos_overlays(ui: &mut Ui, o: &crate::perfil::Overlays) {
    let v = atual();
    let largura = ui.available_width().min(560.0);
    let (area, _) = ui.allocate_exact_size(vec2(largura, largura * 0.42), Sense::hover());
    let mut p = ui.painter().with_clip_rect(area);
    p.rect_filled(area, 12, Color32::from_rgb(0x2c, 0x3e, 0x50));
    p.rect_filled(
        Rect::from_min_max(pos2(area.left(), area.center().y + 20.0), area.max),
        12,
        Color32::from_rgb(0x1f, 0x2d, 0x3a),
    );
    p.rect_stroke(area, 12, Stroke::new(1.0, v.linha()), StrokeKind::Inside);
    if !o.ligados {
        p.set_opacity(0.45);
    }
    let mut usados: Vec<(Canto, f32)> = Vec::new();
    for qual in Qual::TODOS {
        let config = qual.configuracao(o);
        if !config.ligado {
            continue;
        }
        let linhas = match qual {
            Qual::Quem => vec![
                (Icone::Pessoa, "Ana".to_string(), None),
                (Icone::Pessoa, "Bruno".into(), None),
            ],
            Qual::Avisos => vec![(
                Icone::Pessoa,
                tf(T::EntrouNome, &[("nome", &"Bruno")]),
                None,
            )],
            Qual::Estado => vec![
                (Icone::Antena, t(T::AoVivo).into(), Some(v.vivo())),
                (Icone::Som, t(T::ComSom).into(), None),
            ],
        };
        // Reduzido na mesma proporção da tela.
        let mut pequeno = config.clone();
        pequeno.tamanho = (config.tamanho * 4 / 5).max(10);
        let q = Quadro::novo(&pequeno, linhas, &v);
        let tamanho = q.medir(&p);
        let desvio: f32 = usados
            .iter()
            .filter(|(canto, _)| *canto == config.canto)
            .map(|(_, y)| y + 4.0)
            .sum();
        usados.push((config.canto, tamanho.y));
        let em = posicao(config.canto, area, tamanho, 10.0);
        let em = if em.y > area.center().y {
            em - vec2(0.0, desvio)
        } else {
            em + vec2(0.0, desvio)
        };
        q.pintar(&p, Rect::from_min_size(em, tamanho));
    }
}

pub const fn nome_do_tema(p: TemaPronto) -> T {
    match p {
        TemaPronto::Escuro => T::TemaEscuro,
        TemaPronto::Claro => T::TemaClaro,
        TemaPronto::AzulNoite => T::TemaAzulNoite,
        TemaPronto::Neon => T::TemaNeon,
        TemaPronto::Jardim => T::TemaJardim,
        TemaPronto::Horizonte => T::TemaHorizonte,
    }
}

/// Um tema em miniatura: o fundo, o painel e um botão. Devolve `true` no clique.
pub fn amostra(ui: &mut Ui, aberto: &Aberto, nome: &str, marcada: bool) -> bool {
    let fora = atual();
    let (area, resposta) = ui.allocate_exact_size(vec2(132.0, 108.0), Sense::click());
    resposta
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, marcada, nome));
    let quadro = Rect::from_min_size(area.min, vec2(132.0, 82.0));
    let v = aberto.visual(Tela::Start);
    let p = ui
        .painter()
        .with_clip_rect(quadro.intersect(ui.clip_rect()));
    let mut fundo = v.e.window.clone();
    fundo.borda.raio = 10.0;
    caixa(&p, quadro, &fundo, &v);
    let botao = Rect::from_center_size(quadro.center() - vec2(0.0, 12.0), vec2(84.0, 20.0));
    for i in 0..2 {
        let lugar = botao.translate(vec2(0.0, 26.0 * i as f32));
        caixa(&p, lugar, &v.e.button.1, &v);
        let galera = p.layout_job(crate::visual::trabalho(
            "Aa",
            &v.e.button.0,
            11.0,
            cor(v.e.button.0.cor),
        ));
        p.galley(
            lugar.center() - galera.size() / 2.0,
            galera,
            Color32::PLACEHOLDER,
        );
    }
    let traco = if marcada {
        Stroke::new(2.5, fora.texto())
    } else {
        Stroke::new(1.0, fora.linha())
    };
    ui.painter()
        .rect_stroke(quadro, 10, traco, StrokeKind::Outside);
    let galera = ui.painter().layout_job(crate::visual::trabalho(
        nome,
        &fora.e.text,
        12.5,
        fora.texto(),
    ));
    ui.painter().galley(
        pos2(
            area.center().x - galera.size().x / 2.0,
            quadro.bottom() + 6.0,
        ),
        galera,
        fora.texto(),
    );
    resposta
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn sobre(ui: &mut Ui) {
    let v = atual();
    c::linha(ui, t(T::Versao), "", |ui| {
        c::numa_linha(ui, VERSION, &v.e.text, v.e.text.tamanho, v.texto());
    });
    c::linha(ui, t(T::Sistema), "", |ui| {
        c::numa_linha(
            ui,
            &resumo_do_sistema(),
            &v.e.text,
            v.e.text.tamanho,
            v.texto(),
        );
    });
    if let Some(pasta) = crate::perfil::pasta() {
        let erros = pasta.join(crate::ARQUIVO_DE_ERROS);
        c::linha(ui, t(T::PastaDoStream), t(T::PastaExplica), |ui| {
            if c::botao(ui, t(T::AbrirPasta)).clicked() {
                crate::transmissor::abrir_pasta_com(&erros);
            }
        });
    }
    ui.allocate_space(Vec2::new(0.0, 4.0));
    c::apoio(ui, t(T::FontesLivres));
}
