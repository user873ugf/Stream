//! Tela Transmitir: a lista do que mostrar, a imagem, as opções e as pessoas.
//!
//! Só desenha e repassa cliques; quem trabalha é o [`Transmissor`]. As partes trocam de lugar
//! conforme a organização escolhida.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{
    self, Align, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};
use stream_capture::{Borda, ErroCaptura};
use stream_core::{Resolucao, nome_amigavel};
use stream_net::Permissao;
use stream_tema::OndeIcone;
use stream_tema::botoes::{Acao, Lugar};

use crate::botoes::{self, Padrao};
use crate::desenho::{self, Prancheta};
use crate::erros::{self, Leitor};
use crate::lista::Item;
use crate::medidas::megabits;
use crate::perfil::{
    LugarDaLista, LugarDasPessoas, Organizacao, Perfil, Reconhecimento, texto_do_reconhecimento,
};
use crate::textos::{T, t, tf};
use crate::transmissor::{EscolhaDeSom, Transmissor, abrir_pasta_com};
use crate::visual::componentes::{self as c, ALTURA, Botao, Cara};
use crate::visual::icones::{self, Icone};
use crate::visual::{atual, caixa, cor, so_borda};

pub struct Transmitir {
    perfil: Rc<RefCell<Perfil>>,
    /// Pessoa com os botões abertos (clicou no nome).
    aberta: Option<u64>,
    minimizadas_abertas: bool,
    organizando: bool,
    desenhando: bool,
    prancheta: Prancheta,
    copiado: Option<std::time::Instant>,
}

/// Divide a área do painel nas partes da tela.
struct Partes {
    lista: Option<Rect>,
    opcoes: Rect,
    video: Rect,
    pessoas: Option<Rect>,
    /// Linhas entre elas.
    linhas: Vec<[egui::Pos2; 2]>,
}

fn dividir(area: Rect, o: &Organizacao, largura_da_lista: f32, com_pessoas: bool) -> Partes {
    let mut resto = area;
    let mut linhas = Vec::new();
    let mut tirar = |resto: &mut Rect, lado: LugarDaLista, quanto: f32, embaixo: bool| -> Rect {
        let antes = *resto;
        let (parte, linha) = match lado {
            LugarDaLista::Esquerda => {
                resto.min.x += quanto;
                (
                    antes.with_max_x(resto.min.x),
                    [resto.left_top(), resto.left_bottom()],
                )
            }
            LugarDaLista::Direita => {
                resto.max.x -= quanto;
                (
                    antes.with_min_x(resto.max.x),
                    [resto.right_top(), resto.right_bottom()],
                )
            }
            LugarDaLista::Topo | LugarDaLista::Menu if !embaixo => {
                resto.min.y += quanto;
                (
                    antes.with_max_y(resto.min.y),
                    [resto.left_top(), resto.right_top()],
                )
            }
            _ => {
                resto.max.y -= quanto;
                (
                    antes.with_min_y(resto.max.y),
                    [resto.left_bottom(), resto.right_bottom()],
                )
            }
        };
        linhas.push(linha);
        parte
    };
    let largura = area.width();
    let lista = match o.lista {
        LugarDaLista::Menu => None,
        LugarDaLista::Topo => Some(tirar(&mut resto, LugarDaLista::Topo, 60.0, false)),
        lado => Some(tirar(
            &mut resto,
            lado,
            largura_da_lista.min(largura * 0.32),
            false,
        )),
    };
    let pessoas = com_pessoas.then(|| match o.pessoas {
        // Sem largura para três colunas, as pessoas vão para baixo.
        LugarDasPessoas::Esquerda if largura >= 760.0 => {
            tirar(&mut resto, LugarDaLista::Esquerda, 224.0, false)
        }
        LugarDasPessoas::Direita if largura >= 760.0 => {
            tirar(&mut resto, LugarDaLista::Direita, 224.0, false)
        }
        _ => tirar(
            &mut resto,
            LugarDaLista::Topo,
            (area.height() * 0.3).clamp(90.0, 170.0),
            true,
        ),
    });
    let opcoes = tirar(&mut resto, LugarDaLista::Topo, 72.0, o.opcoes_embaixo);
    Partes {
        lista,
        opcoes,
        video: resto,
        pessoas,
        linhas,
    }
}

/// Um pedaço da tela com margem, cortado no próprio tamanho.
fn dentro<R>(
    ui: &mut Ui,
    nome: &str,
    area: Rect,
    margem: Margin,
    conteudo: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut filho = ui.new_child(
        UiBuilder::new()
            .id_salt(nome)
            .max_rect(area - margem)
            .layout(Layout::top_down(Align::Min)),
    );
    filho.set_clip_rect(area.intersect(ui.clip_rect()));
    conteudo(&mut filho)
}

/// Imagem centralizada na área, na proporção dela. Devolve onde ficou.
pub fn encaixar(area: Rect, imagem: Vec2) -> Rect {
    let escala = (area.size() / imagem.max(Vec2::splat(1.0))).min_elem();
    Rect::from_center_size(area.center(), imagem * escala)
}

impl Transmitir {
    pub fn nova(perfil: Rc<RefCell<Perfil>>) -> Self {
        Self {
            perfil,
            aberta: None,
            minimizadas_abertas: false,
            organizando: false,
            desenhando: false,
            prancheta: Prancheta::nova(0),
            copiado: None,
        }
    }

    /// Desenha a tela. Devolve `true` se a pessoa clicou em voltar.
    pub fn ui(&mut self, ui: &mut Ui, motor: &mut Transmissor) -> bool {
        let ctx = ui.ctx().clone();
        motor.lista.atualizar(&ctx, motor.ao_vivo());
        let area = ui.max_rect();
        let margem = if area.width() < 760.0 { 14.0 } else { 28.0 };
        let topo = area.with_max_y(area.top() + 56.0);
        let voltar = dentro(ui, "topo", topo, Margin::symmetric(margem as i8, 8), |ui| {
            self.topo(ui, motor)
        });
        let corpo = Rect::from_min_max(
            pos2(area.left() + margem, topo.bottom() + 4.0),
            area.max - Vec2::splat(margem),
        );
        let v = atual();
        caixa(ui.painter(), corpo, &v.e.panel, &v);
        let o = self.perfil.borrow().configuracoes.organizacao;
        let com_pessoas = motor.sala.as_ref().is_some_and(|s| {
            !s.pedidos().is_empty() || !s.espectadores().is_empty() || !s.falhas().is_empty()
        });
        let partes = dividir(corpo, &o, v.e.largura_da_coluna, com_pessoas);
        for linha in &partes.linhas {
            ui.painter()
                .line_segment(*linha, Stroke::new(1.0, v.linha()));
        }
        if let Some(area) = partes.lista {
            if o.lista == LugarDaLista::Topo {
                dentro(ui, "lista", area, Margin::symmetric(12, 10), |ui| {
                    self.lista_deitada(ui, motor);
                });
            } else {
                dentro(ui, "lista", area, Margin::same(10), |ui| {
                    self.lista_em_pe(ui, motor);
                });
            }
        }
        dentro(ui, "opcoes", partes.opcoes, Margin::same(12), |ui| {
            self.opcoes(ui, motor, o.lista == LugarDaLista::Menu);
        });
        dentro(ui, "video", partes.video, Margin::same(16), |ui| {
            self.video(ui, motor);
        });
        if let Some(area) = partes.pessoas {
            dentro(ui, "pessoas", area, Margin::same(12), |ui| {
                self.pessoas(ui, motor);
            });
        }
        if self.organizando {
            let mut o = o;
            let (_, fora) = c::dialogo(&ctx, "organizar", 520.0, |ui| {
                ui.horizontal(|ui| {
                    c::subtitulo(ui, t(T::Organizar));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if c::botao(ui, t(T::Pronto)).clicked() {
                            self.organizando = false;
                        }
                    });
                });
                ui.add_space(8.0);
                organizacao(ui, &mut o);
            });
            if fora {
                self.organizando = false;
            }
            let mut perfil = self.perfil.borrow_mut();
            if perfil.configuracoes.organizacao != o {
                perfil.configuracoes.organizacao = o;
                perfil.salvar_configuracoes();
            }
        }
        self.aviso_da_previa(&ctx, motor);
        voltar
    }

    /// Voltar, o título e os botões da tela.
    fn topo(&mut self, ui: &mut Ui, motor: &mut Transmissor) -> bool {
        let estreita = ui.available_width() < 860.0;
        let ao_vivo = motor.ao_vivo();
        let mut acao = None;
        let mut voltar = false;
        let copiado = self
            .copiado
            .is_some_and(|c| c.elapsed() < std::time::Duration::from_secs(2));
        let mut padroes =
            vec![Padrao::novo(Acao::Organizar, t(T::Organizar), Icone::Organizar).cara(Cara::Leve)];
        if ao_vivo {
            padroes.push(
                Padrao::novo(Acao::Desenhar, t(T::Desenhar), Icone::Lapis)
                    .cara(Cara::Leve)
                    .ligado(motor.atual.is_some() && !motor.pausada),
            );
            padroes.push(Padrao::novo(
                Acao::CopiarConvite,
                t(if copiado {
                    T::Copiado
                } else {
                    T::CopiarConvite
                }),
                if copiado { Icone::Certo } else { Icone::Copiar },
            ));
            padroes.push(if motor.pausada {
                Padrao::novo(Acao::Pausar, t(T::Retomar), Icone::Play)
            } else {
                Padrao::novo(Acao::Pausar, t(T::Pausar), Icone::Pausar)
            });
            padroes.push(
                Padrao::novo(Acao::Encerrar, t(T::EncerrarStream), Icone::Parar).cara(Cara::Perigo),
            );
        } else {
            padroes.push(
                Padrao::novo(Acao::AbrirStream, t(T::AbrirStream), Icone::Antena)
                    .cara(Cara::Primario)
                    .ligado(motor.atual.is_some()),
            );
        }
        ui.horizontal(|ui| {
            voltar = Botao::icone(Icone::Voltar, t(T::Voltar))
                .cara(Cara::Leve)
                .mostrar(ui)
                .clicked();
            let v = atual();
            if !estreita || !ao_vivo {
                let titulo = crate::visual::trabalho(
                    t(T::Transmitir),
                    &v.e.heading,
                    v.e.heading.tamanho,
                    v.texto(),
                );
                ui.add(egui::Label::new(titulo).extend());
            }
            if ao_vivo {
                ao_vivo_na_tela(ui, motor.pausada);
            }
            acao = botoes::barra(ui, &padroes, Lugar::Esquerda, estreita);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                acao = acao.or(botoes::barra(ui, &padroes, Lugar::Direita, estreita));
            });
        });
        match acao {
            Some(Acao::Organizar) => self.organizando = true,
            Some(Acao::Desenhar) => self.desenhando = !self.desenhando,
            Some(Acao::AbrirStream) => {
                motor.abrir_sala();
                self.desenhando = false;
            }
            Some(Acao::CopiarConvite) => {
                if let Some(sala) = &motor.sala {
                    ui.ctx().copy_text(sala.convite());
                    self.copiado = Some(std::time::Instant::now());
                }
            }
            Some(Acao::Pausar) => motor.definir_pausa(!motor.pausada),
            Some(Acao::Encerrar) => motor.encerrar(),
            _ => {}
        }
        voltar
    }

    fn lista_em_pe(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                self.conteudo_da_lista(ui, motor);
            });
    }

    /// As linhas da lista, em grupos. Vale para a coluna e para o menu.
    fn conteudo_da_lista(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        if let Some(erro) = &motor.lista.erro {
            let texto = match erro {
                ErroCaptura::NaoSuportado => t(T::SemCaptura).to_string(),
                outro => crate::transmissor::texto_da_captura(outro),
            };
            c::alerta(ui, &texto);
            return;
        }
        if !motor.lista.pronta() {
            c::apoio(ui, t(T::ProcurandoFontes));
            return;
        }
        let itens = motor.lista.itens.clone();
        let mut escolhido = None;
        let grupos = [
            (T::GrupoTelas, itens.iter().filter(|i| i.e_tela()).collect()),
            (
                T::GrupoJanelas,
                itens
                    .iter()
                    .filter(|i| !i.e_tela() && !i.fonte.minimizada)
                    .collect::<Vec<_>>(),
            ),
        ];
        for (nome, grupo) in grupos {
            if grupo.is_empty() {
                continue;
            }
            cabecalho(ui, t(nome), None);
            for item in grupo {
                if self.linha_da_fonte(ui, motor, item, 0.0) {
                    escolhido = Some(item.clone());
                }
            }
            ui.add_space(8.0);
        }
        let minimizadas: Vec<&Item> = itens.iter().filter(|i| i.fonte.minimizada).collect();
        if !minimizadas.is_empty() {
            let nome = format!("{} ({})", t(T::GrupoMinimizadas), minimizadas.len());
            if cabecalho(ui, &nome, Some(self.minimizadas_abertas)) {
                self.minimizadas_abertas = !self.minimizadas_abertas;
            }
            if self.minimizadas_abertas {
                for item in minimizadas {
                    if self.linha_da_fonte(ui, motor, item, 0.0) {
                        escolhido = Some(item.clone());
                    }
                }
            }
        }
        if let Some(item) = escolhido {
            motor.escolher(&item);
        }
    }

    fn lista_deitada(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        if motor.lista.erro.is_some() || !motor.lista.pronta() {
            self.conteudo_da_lista(ui, motor);
            return;
        }
        let itens = motor.lista.itens.clone();
        let mut escolhido = None;
        egui::ScrollArea::horizontal()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // As minimizadas por último, como na coluna.
                    for minimizada in [false, true] {
                        for item in itens.iter().filter(|i| i.fonte.minimizada == minimizada) {
                            if self.linha_da_fonte(ui, motor, item, 150.0) {
                                escolhido = Some(item.clone());
                            }
                        }
                    }
                });
            });
        if let Some(item) = escolhido {
            motor.escolher(&item);
        }
    }

    /// Uma fonte da lista (`largura` 0: toda a largura). Devolve `true` no clique.
    fn linha_da_fonte(&self, ui: &mut Ui, motor: &Transmissor, item: &Item, largura: f32) -> bool {
        let v = atual();
        let no_ar = motor
            .atual
            .as_ref()
            .is_some_and(|f| f.item.fonte.id == item.fonte.id);
        let na_previa = motor
            .previa
            .as_ref()
            .is_some_and(|f| f.item.fonte.id == item.fonte.id);
        let largura = if largura > 0.0 {
            largura
        } else {
            ui.available_width()
        };
        let (area, resposta) = ui.allocate_exact_size(vec2(largura, 40.0), Sense::click());
        let nome = item.nome();
        resposta.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, no_ar || na_previa, &nome)
        });
        let p = ui.painter();
        let base = cor(v.e.sidebar.0.cor);
        if no_ar {
            p.rect_filled(area, 9, base.gamma_multiply(0.14));
        } else if resposta.hovered() || resposta.has_focus() || na_previa {
            p.rect_filled(area, 9, base.gamma_multiply(0.07));
        }
        if na_previa {
            p.rect_stroke(
                area.shrink(1.0),
                9,
                Stroke::new(1.5, v.alerta()),
                StrokeKind::Inside,
            );
        }
        let mut x = area.left() + 10.0;
        let com_icones = self.perfil.borrow().configuracoes.organizacao.com_icones;
        let apagada = item.fonte.minimizada;
        if com_icones {
            let lugar = Rect::from_center_size(pos2(x + 10.0, area.center().y), Vec2::splat(20.0));
            match motor.lista.icone(item.fonte.id) {
                Some(textura) => {
                    let claro = if apagada { 140 } else { 255 };
                    p.image(
                        textura.id(),
                        lugar,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        egui::Color32::from_white_alpha(claro),
                    );
                }
                None => {
                    let icone = if item.e_tela() {
                        Icone::Tv
                    } else {
                        Icone::Janela
                    };
                    let estilo = if v.e.icon.aparece(OndeIcone::Coluna) {
                        v.e.icon.estilo
                    } else {
                        stream_tema::EstiloDeIcone::Linha
                    };
                    icones::com_estilo(p, lugar.shrink(1.0), icone, base, estilo);
                }
            }
            x += 30.0;
        }
        let ponto = if no_ar && motor.ao_vivo() { 16.0 } else { 0.0 };
        let mut job = crate::visual::trabalho(
            &nome,
            &v.e.sidebar.0,
            v.e.sidebar.0.tamanho,
            if apagada {
                base.gamma_multiply(0.6)
            } else {
                base
            },
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(area.right() - x - 8.0 - ponto);
        let galera = p.layout_job(job);
        p.galley(
            pos2(x, area.center().y - galera.size().y / 2.0),
            galera,
            base,
        );
        if ponto > 0.0 {
            p.circle_filled(pos2(area.right() - 12.0, area.center().y), 4.0, v.vivo());
        }
        let dica = item.dica();
        let clicou = resposta.clicked();
        let resposta = resposta.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !dica.is_empty() {
            resposta.on_hover_text(dica);
        }
        clicou
    }

    /// Qualidade, som, volume e detalhes.
    fn opcoes(&mut self, ui: &mut Ui, motor: &mut Transmissor, com_lista: bool) {
        egui::ScrollArea::horizontal()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if com_lista {
                        let nome = motor
                            .previa
                            .as_ref()
                            .or(motor.atual.as_ref())
                            .map_or_else(|| t(T::Escolher).into(), |f| f.item.nome());
                        c::seletor(ui, t(T::OQueMostrar), &nome, 190.0, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(320.0)
                                .show(ui, |ui| self.conteudo_da_lista(ui, motor));
                        });
                    }
                    c::seletor(
                        ui,
                        t(T::Qualidade),
                        nome_da_qualidade(motor.resolucao),
                        122.0,
                        |ui| {
                            for r in Resolucao::PARA_TRANSMITIR {
                                if c::item(ui, nome_da_qualidade(r), r == motor.resolucao).clicked()
                                {
                                    motor.definir_resolucao(r);
                                }
                            }
                        },
                    );
                    self.opcao_de_som(ui, motor);
                    if stream_audio::suportado() {
                        self.opcao_de_volume(ui, motor);
                    }
                    if motor.atual.is_some() {
                        self.detalhes(ui, motor);
                    }
                });
            });
    }

    fn opcao_de_som(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let automatico = |motor: &Transmissor| match &motor.atual {
            Some(f) => {
                let mut nome = motor.nome_do_som(&f.item);
                if motor.escolha_de_som != EscolhaDeSom::Automatico {
                    nome.clear();
                }
                nome
            }
            None => String::new(),
        };
        let valor = if stream_audio::suportado() {
            match &motor.escolha_de_som {
                EscolhaDeSom::Automatico => match automatico(motor).as_str() {
                    "" => t(T::Automatico).to_string(),
                    nome => format!("{} ({nome})", t(T::Automatico)),
                },
                EscolhaDeSom::PcInteiro => t(T::PcInteiro).into(),
                EscolhaDeSom::Aplicativo { nome, .. } => nome.clone(),
                EscolhaDeSom::Nenhum => t(T::SemSom).into(),
            }
        } else {
            t(T::SemSom).into()
        };
        c::seletor(ui, t(T::Som), &valor, 190.0, |ui| {
            if !stream_audio::suportado() {
                c::apoio(ui, t(T::SomNaoFunciona));
                return;
            }
            let mut nova = None;
            for (escolha, nome) in [
                (EscolhaDeSom::Automatico, T::Automatico),
                (EscolhaDeSom::PcInteiro, T::PcInteiro),
                (EscolhaDeSom::Nenhum, T::SemSom),
            ] {
                if c::item(ui, t(nome), motor.escolha_de_som == escolha).clicked() {
                    nova = Some(escolha);
                }
            }
            if stream_audio::suporta_som_de_aplicativo() {
                cabecalho(ui, t(T::UmAplicativo), None);
                if motor.lista.apps.is_empty() {
                    c::apoio(ui, t(T::NenhumAplicativo));
                }
                for app in &motor.lista.apps {
                    let nome = nome_amigavel(&app.nome);
                    let marcado = matches!(
                        &motor.escolha_de_som,
                        EscolhaDeSom::Aplicativo { pid, .. } if *pid == app.pid
                    );
                    let icone = app.tocando.then_some(Icone::Som);
                    let largura = ui.available_width();
                    if Botao::novo(&nome)
                        .com_icone(icone)
                        .cara(Cara::Leve)
                        .selecionado(marcado)
                        .a_esquerda()
                        .minimo(vec2(largura, 32.0))
                        .mostrar(ui)
                        .clicked()
                    {
                        nova = Some(EscolhaDeSom::Aplicativo { pid: app.pid, nome });
                    }
                }
            } else {
                c::apoio(ui, t(T::SomDeAppNaoFunciona));
            }
            if let Some(nova) = nova {
                motor.escolha_de_som = nova;
            }
        });
    }

    fn opcao_de_volume(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let valor = format!("{:.0} %", motor.ganho * 100.0);
        c::seletor(ui, t(T::Volume), &valor, 116.0, |ui| {
            ui.set_width(260.0);
            let mut porcento = motor.ganho * 100.0;
            let maximo = stream_audio::GANHO_MAXIMO * 100.0;
            let r = c::deslizador(ui, &mut porcento, 100.0..=maximo, 5.0, " %");
            if r.changed() {
                motor.definir_ganho(porcento / 100.0);
            }
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                let mut perfil = self.perfil.borrow_mut();
                perfil.configuracoes.ganho_do_som = porcento.round() as u16;
                perfil.salvar_configuracoes();
            }
            c::apoio(ui, t(T::VolumeExplica));
        });
    }

    /// O botão de informações: codec, tamanho, quadros, som e o clipe de teste.
    fn detalhes(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let resposta = Botao::icone(Icone::Info, t(T::Detalhes))
            .minimo(vec2(48.0, 48.0))
            .mostrar(ui);
        egui::Popup::menu(&resposta)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(340.0);
                c::subtitulo(ui, t(T::Detalhes));
                for linha in motor.detalhes() {
                    c::texto(ui, &linha);
                }
                let medida = &motor.medida;
                c::apoio(
                    ui,
                    &format!(
                        "{} · {}",
                        tf(
                            T::QuadrosPorSegundo,
                            &[("n", &format!("{:.0}", medida.quadros_por_segundo))]
                        ),
                        megabits(medida.bits_por_segundo)
                    ),
                );
                if let Some(f) = &motor.atual {
                    let (l, a) = f.tamanho;
                    c::apoio(ui, &tf(T::FonteDe, &[("tamanho", &format!("{l} × {a}"))]));
                    let borda = match f.borda() {
                        Borda::SemSuporte | Borda::Negada => Some(t(T::BordaContinua)),
                        _ => None,
                    };
                    if let Some(borda) = borda {
                        c::apoio(ui, borda);
                    }
                }
                match (&motor.som, &motor.erro_do_som) {
                    (_, Some(erro)) => {
                        c::alerta(ui, &tf(T::ProblemaNoSom, &[("erro", erro)]));
                    }
                    (Some(som), None) => {
                        let estado = som.estado();
                        if let Some(erro) = &estado.erro {
                            c::alerta(ui, &tf(T::ProblemaNoSom, &[("erro", erro)]));
                        } else {
                            ui.horizontal(|ui| {
                                c::apoio(ui, t(T::Som));
                                ui.add(
                                    egui::ProgressBar::new(estado.nivel)
                                        .desired_width(160.0)
                                        .desired_height(6.0),
                                );
                            });
                        }
                        if motor.som_inclui_o_stream() {
                            c::apoio(ui, t(T::SonsCalados));
                        }
                    }
                    (None, None) => {}
                }
                ui.separator();
                if motor.gravando.is_some() {
                    c::apoio(ui, t(T::GravandoTeste));
                } else if c::botao(ui, t(T::GravarTeste)).clicked() {
                    motor.gravar_clipe();
                }
                match &motor.clipe {
                    Some(Ok(caminho)) => {
                        c::apoio(ui, &caminho.display().to_string());
                        if c::botao(ui, t(T::AbrirPasta)).clicked() {
                            abrir_pasta_com(caminho);
                        }
                    }
                    Some(Err(erro)) => {
                        c::alerta(ui, &tf(T::TesteFalhou, &[("erro", erro)]));
                    }
                    None => {}
                }
            });
    }

    /// A imagem que está no ar ou a prévia privada, com os avisos em cima.
    fn video(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let v = atual();
        ui.spacing_mut().item_spacing.y = 10.0;
        if let Some(erro) = motor.erro_da_sala.clone()
            && erros::cartao(ui, &erro, Leitor::Transmite, None)
        {
            motor.erro_da_sala = None;
        }
        if let Some(erro) = motor.erro.clone() {
            c::cartao(ui, Some(v.alerta()), |ui| {
                ui.horizontal(|ui| {
                    c::icone(ui, Icone::Alerta, 18.0, v.alerta());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Botao::icone(Icone::Fechar, t(T::Dispensar))
                            .cara(Cara::Leve)
                            .minimo(vec2(28.0, 28.0))
                            .mostrar(ui)
                            .clicked()
                        {
                            motor.erro = None;
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| c::texto(ui, &erro));
                    });
                });
            });
        }
        if let Some(nome) = &motor.perdida {
            let quantas = motor.nomes().len();
            c::cartao(ui, Some(v.alerta()), |ui| {
                c::subtitulo(ui, &tf(T::FonteFechou, &[("nome", nome)]));
                if motor.ao_vivo() {
                    c::apoio(
                        ui,
                        &match quantas {
                            0 => t(T::SalaContinuaVazia).to_string(),
                            1 => t(T::UmaPessoaVera).to_string(),
                            n => tf(T::PessoasVerao, &[("n", &n)]),
                        },
                    );
                }
            });
        }
        if motor.previa.is_some() {
            self.previa_privada(ui, motor);
            return;
        }
        let area = ui.available_rect_before_wrap();
        let Some(fluxo) = &motor.atual else {
            if motor.perdida.is_none() {
                no_meio(ui, area, t(T::EscolhaAoLado));
            }
            return;
        };
        let minimizada = motor
            .lista
            .itens
            .iter()
            .any(|i| i.fonte.id == fluxo.item.fonte.id && i.fonte.minimizada);
        let Some(textura) = &fluxo.imagem else {
            let texto = if minimizada {
                tf(T::EstaMinimizada, &[("nome", &fluxo.item.nome())])
            } else {
                t(T::EsperandoImagem).into()
            };
            no_meio(ui, area, &texto);
            return;
        };
        let com_desenho = self.desenhando && motor.ao_vivo() && !motor.pausada;
        let lugar = if com_desenho {
            area.with_min_x(area.left() + 52.0)
        } else {
            area
        };
        let imagem = encaixar(lugar, textura.resolution_vec2());
        pintar_imagem(ui, textura, imagem, if motor.pausada { 90 } else { 255 });
        if let Some(sala) = &motor.sala {
            let lousa = sala.lousa();
            desenho::pintar(ui.painter(), imagem, &lousa);
            if com_desenho {
                let nome = self.perfil.borrow().configuracoes.nome.clone();
                let mut comandos = dentro(
                    ui,
                    "ferramentas",
                    area.with_max_x(area.left() + 44.0),
                    Margin::same(0),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                egui::Frame::new()
                                    .fill(cor(v.botao()))
                                    .corner_radius(12)
                                    .inner_margin(5)
                                    .show(ui, |ui| {
                                        botao_de_interacao(ui, sala);
                                        self.prancheta.barra(
                                            ui,
                                            Permissao::Desenhar,
                                            true,
                                            area.height() - 56.0,
                                        )
                                    })
                                    .inner
                            })
                            .inner
                    },
                );
                comandos.extend(self.prancheta.usar(
                    ui,
                    imagem,
                    Permissao::Desenhar,
                    &lousa,
                    (0, true),
                    0,
                ));
                for comando in comandos {
                    sala.desenhar(&nome, comando);
                }
            }
        }
        if motor.pausada {
            etiqueta(ui, imagem, t(T::PausadaExplica), v.alerta());
        } else if minimizada {
            etiqueta(
                ui,
                imagem,
                &tf(T::EstaMinimizada, &[("nome", &fluxo.item.nome())]),
                v.alerta(),
            );
        }
    }

    /// O que vai ao ar se a pessoa confirmar.
    fn previa_privada(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let v = atual();
        let Some(previa) = &motor.previa else {
            return;
        };
        let (nome, som) = (previa.item.nome(), motor.nome_do_som(&previa.item));
        let no_ar = motor.atual.as_ref().map(|f| f.item.nome());
        let mut acao = None;
        c::cartao(ui, Some(v.alerta()), |ui| {
            ui.horizontal_wrapped(|ui| {
                c::icone(ui, Icone::Olho, 18.0, v.alerta());
                c::subtitulo(ui, t(T::SoVoceVe));
            });
            let mut texto = tf(T::PreviaDe, &[("nome", &nome), ("som", &som)]);
            if let Some(no_ar) = no_ar {
                texto = format!("{texto} {}", tf(T::NoArAgora, &[("nome", &no_ar)]));
            }
            c::apoio(ui, &texto);
            ui.horizontal_wrapped(|ui| {
                if Botao::novo(t(T::TransmitirEsta))
                    .cara(Cara::Primario)
                    .mostrar(ui)
                    .clicked()
                {
                    acao = Some(true);
                }
                if c::botao(ui, t(T::Cancelar)).clicked() {
                    acao = Some(false);
                }
            });
        });
        let area = ui.available_rect_before_wrap();
        match &previa.imagem {
            Some(textura) => {
                let imagem = encaixar(area.shrink(4.0), textura.resolution_vec2());
                pintar_imagem(ui, textura, imagem, 255);
                ui.painter().rect_stroke(
                    imagem.expand(3.0),
                    v.e.video.raio.min(40.0) as u8,
                    Stroke::new(2.0, v.alerta()),
                    StrokeKind::Outside,
                );
            }
            None => no_meio(ui, area, t(T::EsperandoImagem)),
        }
        match acao {
            Some(true) => motor.confirmar_previa(),
            Some(false) => motor.cancelar_previa(),
            None => {}
        }
    }

    /// Linux com a tela inteira no ar: a prévia apareceria nela.
    fn aviso_da_previa(&mut self, ctx: &egui::Context, motor: &mut Transmissor) {
        let Some(item) = motor.avisar_da_previa.clone() else {
            return;
        };
        let (_, fora) = c::dialogo(ctx, "aviso da previa", 440.0, |ui| {
            c::subtitulo(ui, t(T::PreviaApareceria));
            c::apoio(ui, t(T::PreviaApareceriaExplica));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if Botao::novo(t(T::PausarEVer))
                    .cara(Cara::Primario)
                    .mostrar(ui)
                    .clicked()
                {
                    motor.definir_pausa(true);
                    motor.abrir_previa(&item);
                }
                if c::botao(ui, t(T::VerMesmoAssim)).clicked() {
                    motor.abrir_previa(&item);
                }
                if c::botao(ui, t(T::Cancelar)).clicked() {
                    motor.cancelar_previa();
                }
            });
        });
        if fora && motor.avisar_da_previa.is_some() {
            motor.cancelar_previa();
        }
    }

    /// Pedidos para entrar, quem não conseguiu e quem está assistindo.
    fn pessoas(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                self.pedidos(ui, motor);
                self.falhas(ui, motor);
                self.assistindo(ui, motor);
            });
    }

    fn pedidos(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let v = atual();
        let Some(sala) = &motor.sala else { return };
        let tem_lugar = sala.tem_lugar();
        for pedido in sala.pedidos() {
            let reconhecimento = self.perfil.borrow().reconhecer(&pedido.pessoa);
            let suspeito = reconhecimento == Reconhecimento::NomeDeOutro;
            let nome = pedido.pessoa.nome.as_str();
            c::cartao(ui, suspeito.then(|| v.alerta()), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                c::subtitulo(ui, &tf(T::QuerAssistir, &[("nome", &nome)]));
                let texto = texto_do_reconhecimento(&reconhecimento, nome);
                if suspeito {
                    c::alerta(ui, &texto);
                } else {
                    c::apoio(ui, &texto);
                }
                c::apoio(ui, &tf(T::Identidade, &[("codigo", &pedido.pessoa.resumo)]))
                    .on_hover_text(t(T::IdentidadeExplica));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if Botao::novo(t(T::Aceitar))
                        .cara(Cara::Primario)
                        .ativo(tem_lugar)
                        .mostrar(ui)
                        .clicked()
                    {
                        sala.aceitar(pedido.id);
                        self.perfil.borrow_mut().lembrar(&pedido.pessoa);
                    }
                    if c::botao(ui, t(T::Recusar)).clicked() {
                        sala.recusar(pedido.id);
                    }
                });
                if !tem_lugar {
                    c::apoio(
                        ui,
                        &tf(T::SalaCheia, &[("n", &stream_net::MAX_ESPECTADORES)]),
                    );
                }
            });
        }
    }

    fn falhas(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let Some(sala) = &motor.sala else { return };
        for falha in sala.falhas() {
            ui.push_id(falha.id, |ui| {
                if erros::cartao(ui, &falha.erro, Leitor::Transmite, Some(&falha.pessoa.nome)) {
                    sala.dispensar_falha(falha.id);
                }
            });
        }
    }

    fn assistindo(&mut self, ui: &mut Ui, motor: &mut Transmissor) {
        let v = atual();
        let pessoas = motor
            .sala
            .as_ref()
            .map_or_else(Vec::new, |s| s.espectadores());
        for e in &pessoas {
            let taxa = {
                let taxa = motor.taxa(e.id, e.quadros, e.bytes);
                (taxa.quadros_por_segundo, taxa.bits_por_segundo)
            };
            let aberta = self.aberta == Some(e.id);
            let estado = if !e.conectado {
                Some((t(T::Conectando), v.apagado()))
            } else if e.sem_sinal {
                Some((t(T::SemSinal), v.alerta()))
            } else {
                None
            };
            let largura = ui.available_width();
            let resposta = Botao::novo(&e.pessoa.nome)
                .com_icone(Icone::Pessoa)
                .cara(Cara::Leve)
                .selecionado(aberta)
                .a_esquerda()
                .minimo(vec2(largura, ALTURA))
                .mostrar(ui);
            if resposta.clicked() {
                self.aberta = (!aberta).then_some(e.id);
            }
            if let Some((texto, cor)) = estado {
                c::letreiro(ui, texto, &v.e.text, v.e.text.tamanho - 1.0, cor);
            }
            if !aberta {
                continue;
            }
            let Some(sala) = &motor.sala else { return };
            c::cartao(ui, None, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if e.conectado {
                    let mut partes = Vec::new();
                    if let Some(versao) = &e.versao {
                        partes.push(versao.resolucao.nome().to_string());
                        partes.push(versao.codec.nome().to_string());
                    }
                    partes.push(tf(
                        T::QuadrosPorSegundo,
                        &[("n", &format!("{:.0}", taxa.0))],
                    ));
                    partes.push(megabits(taxa.1));
                    c::apoio(ui, &partes.join(" · "));
                }
                c::apoio(ui, &tf(T::Identidade, &[("codigo", &e.pessoa.resumo)]))
                    .on_hover_text(t(T::IdentidadeExplica));
                if let Some(codigo) = &e.codigo_seguranca {
                    c::apoio(ui, &tf(T::CodigoDeSeguranca, &[("codigo", codigo)]))
                        .on_hover_text(t(T::CodigoExplica));
                }
                let mut permissao = e.permissao;
                c::apoio(ui, t(T::PodeFazer));
                if c::opcoes(
                    ui,
                    &mut permissao,
                    &[
                        (Permissao::SoAssistir, t(T::SoAssistir).into()),
                        (Permissao::Apontar, t(T::DesenhoApontar).into()),
                        (Permissao::Desenhar, t(T::Desenhar).into()),
                    ],
                ) {
                    sala.definir_permissao(e.id, permissao);
                    // Dar permissão a alguém já é pedir a interação.
                    if permissao > Permissao::SoAssistir && !sala.interacao() && !motor.pausada {
                        sala.definir_interacao(true);
                    }
                }
                if Botao::novo(t(T::Remover))
                    .cara(Cara::Perigo)
                    .mostrar(ui)
                    .clicked()
                {
                    sala.remover(e.id);
                    self.aberta = None;
                }
            });
        }
    }
}

/// O cadeado que libera ou bloqueia, na hora, os desenhos de quem assiste.
fn botao_de_interacao(ui: &mut Ui, sala: &stream_net::Transmissao) {
    let ligada = sala.interacao();
    let (icone, nome) = if ligada {
        (Icone::Aberto, T::InteracaoLigada)
    } else {
        (Icone::Cadeado, T::InteracaoBloqueada)
    };
    if Botao::icone(icone, t(nome))
        .cara(if ligada { Cara::Primario } else { Cara::Leve })
        .minimo(vec2(32.0, 32.0))
        .mostrar(ui)
        .clicked()
    {
        sala.definir_interacao(!ligada);
    }
    ui.separator();
}

pub fn nome_da_qualidade(r: Resolucao) -> &'static str {
    match r {
        Resolucao::P2160 => "4K",
        outra => outra.nome(),
    }
}

/// O ponto e "Ao vivo", ou "Pausada". Nunca segue as cores do tema da pessoa ao pé da letra:
/// tem que dar para ver sempre.
pub fn ao_vivo_na_tela(ui: &mut Ui, pausada: bool) {
    let v = atual();
    let (texto, cor) = if pausada {
        (t(T::Pausada), v.alerta())
    } else {
        (t(T::AoVivo), v.vivo())
    };
    let (area, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().circle_filled(area.center(), 4.5, cor);
    let mut fonte = v.e.text.clone();
    fonte.peso = 600;
    let job = crate::visual::trabalho(texto, &fonte, 13.0, cor);
    ui.add(egui::Label::new(job).extend());
}

/// Título de um grupo da lista; com `aberto`, recolhe e abre. Devolve `true` no clique.
fn cabecalho(ui: &mut Ui, nome: &str, aberto: Option<bool>) -> bool {
    let v = atual();
    let c = cor(v.e.sidebar.0.cor).gamma_multiply(0.65);
    let sentido = if aberto.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (area, resposta) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), sentido);
    let mut x = area.left() + 10.0;
    if let Some(aberto) = aberto {
        let seta = if aberto { Icone::Baixo } else { Icone::Direita };
        icones::desenhar(
            ui.painter(),
            Rect::from_center_size(pos2(x + 5.0, area.center().y), Vec2::splat(12.0)),
            seta,
            c,
        );
        x += 16.0;
        resposta
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, true, nome));
    }
    let mut fonte = v.e.sidebar.0.clone();
    fonte.peso = 600;
    let galera = ui
        .painter()
        .layout_job(crate::visual::trabalho(nome, &fonte, 11.5, c));
    ui.painter()
        .galley(pos2(x, area.center().y - galera.size().y / 2.0), galera, c);
    resposta.clicked()
}

/// Texto no meio de uma área vazia.
pub fn no_meio(ui: &mut Ui, area: Rect, texto: &str) {
    let v = atual();
    let mut job = crate::visual::trabalho(texto, &v.e.text, v.e.text.tamanho + 1.0, v.apagado());
    job.wrap.max_width = (area.width() - 40.0).clamp(80.0, 420.0);
    job.halign = Align::Center;
    let galera = ui.painter().layout_job(job);
    let em = pos2(area.center().x, area.center().y - galera.size().y / 2.0);
    ui.painter().galley(em, galera, v.apagado());
}

/// Uma faixa com um aviso, sobre a imagem.
pub fn etiqueta(ui: &Ui, imagem: Rect, texto: &str, c: egui::Color32) {
    let v = atual();
    let mut job = crate::visual::trabalho(texto, &v.e.text, v.e.text.tamanho, egui::Color32::WHITE);
    job.wrap.max_width = (imagem.width() - 60.0).max(80.0);
    let galera = ui.painter().layout_job(job);
    let area = Rect::from_center_size(
        pos2(
            imagem.center().x,
            imagem.top() + 16.0 + galera.size().y / 2.0 + 6.0,
        ),
        galera.size() + vec2(28.0, 14.0),
    );
    ui.painter()
        .rect_filled(area, 10, egui::Color32::from_black_alpha(200));
    ui.painter()
        .rect_stroke(area, 10, Stroke::new(1.0, c), StrokeKind::Inside);
    ui.painter()
        .galley(area.min + vec2(14.0, 7.0), galera, egui::Color32::WHITE);
}

/// A imagem com os cantos e a borda do vídeo do tema.
pub fn pintar_imagem(ui: &Ui, textura: &egui::TextureHandle, area: Rect, claro: u8) {
    let v = atual();
    let raio = v.e.video.raio.min(area.size().min_elem() / 2.0) as u8;
    ui.painter().add(
        egui::epaint::RectShape::filled(area, raio, egui::Color32::from_gray(claro)).with_texture(
            textura.id(),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        ),
    );
    so_borda(ui.painter(), area, &v.e.video);
}

/// As escolhas de organização; servem ao botão "Organizar" e às Configurações.
pub fn organizacao(ui: &mut Ui, o: &mut Organizacao) {
    let com_icones = o.com_icones;
    let mesmo = |a: &Organizacao, b: &Organizacao| {
        (a.lista, a.opcoes_embaixo, a.pessoas) == (b.lista, b.opcoes_embaixo, b.pessoas)
    };
    let nomes = [T::OrgPadrao, T::OrgEspelhado, T::OrgTopo, T::OrgFoco];
    ui.horizontal_wrapped(|ui| {
        for (pronta, nome) in Organizacao::PRONTAS.iter().zip(nomes) {
            if miniatura(ui, pronta, t(nome), mesmo(pronta, o)) {
                *o = Organizacao {
                    com_icones,
                    ..*pronta
                };
            }
        }
    });
    ui.add_space(6.0);
    c::apoio(ui, t(T::OrgLista));
    c::opcoes(
        ui,
        &mut o.lista,
        &[
            (LugarDaLista::Esquerda, t(T::Esquerda).into()),
            (LugarDaLista::Direita, t(T::Direita).into()),
            (LugarDaLista::Topo, t(T::EmCima).into()),
            (LugarDaLista::Menu, t(T::NumMenu).into()),
        ],
    );
    c::apoio(ui, t(T::OrgOpcoes));
    c::opcoes(
        ui,
        &mut o.opcoes_embaixo,
        &[(false, t(T::EmCima).into()), (true, t(T::Embaixo).into())],
    );
    c::apoio(ui, t(T::OrgPessoas));
    c::opcoes(
        ui,
        &mut o.pessoas,
        &[
            (LugarDasPessoas::Esquerda, t(T::Esquerda).into()),
            (LugarDasPessoas::Direita, t(T::Direita).into()),
            (LugarDasPessoas::Baixo, t(T::Embaixo).into()),
        ],
    );
    c::apoio(ui, t(T::OrgItens));
    c::opcoes(
        ui,
        &mut o.com_icones,
        &[
            (true, t(T::IconeENome).into()),
            (false, t(T::SoNome).into()),
        ],
    );
}

/// Desenho pequeno de uma organização. Devolve `true` no clique.
fn miniatura(ui: &mut Ui, o: &Organizacao, nome: &str, marcada: bool) -> bool {
    let v = atual();
    let (area, resposta) = ui.allocate_exact_size(vec2(112.0, 88.0), Sense::click());
    resposta
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, marcada, nome));
    let p = ui.painter();
    let quadro = Rect::from_min_size(area.min, vec2(112.0, 64.0));
    p.rect_filled(quadro, 8, cor(v.botao()));
    let traco = if marcada {
        Stroke::new(2.0, v.texto())
    } else {
        Stroke::new(1.0, v.linha())
    };
    p.rect_stroke(quadro, 8, traco, StrokeKind::Inside);
    // As mesmas contas da tela, numa escala pequena.
    let grande = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 560.0));
    let partes = dividir(grande, o, 196.0, true);
    let menor = |r: Rect| {
        let e = (quadro.size() - Vec2::splat(10.0)) / grande.size();
        Rect::from_min_max(
            quadro.min + Vec2::splat(5.0) + r.min.to_vec2() * e,
            quadro.min + Vec2::splat(5.0) + r.max.to_vec2() * e,
        )
        .shrink(1.0)
    };
    for (parte, forte) in [
        (partes.lista, 0.35),
        (Some(partes.opcoes), 0.22),
        (partes.pessoas, 0.35),
        (Some(partes.video), 0.6),
    ] {
        if let Some(r) = parte {
            p.rect_filled(menor(r), 2, v.apagado().gamma_multiply(forte));
        }
    }
    let galera = p.layout_job(crate::visual::trabalho(nome, &v.e.text, 12.0, v.texto()));
    p.galley(
        pos2(
            area.center().x - galera.size().x / 2.0,
            quadro.bottom() + 5.0,
        ),
        galera,
        v.texto(),
    );
    resposta
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn as_partes_nao_se_sobrepoem() {
        for largura in [500.0, 800.0, 1600.0] {
            let area = Rect::from_min_size(pos2(28.0, 100.0), vec2(largura, 560.0));
            for lista in [
                LugarDaLista::Esquerda,
                LugarDaLista::Direita,
                LugarDaLista::Topo,
                LugarDaLista::Menu,
            ] {
                for pessoas in [
                    LugarDasPessoas::Esquerda,
                    LugarDasPessoas::Direita,
                    LugarDasPessoas::Baixo,
                ] {
                    for opcoes_embaixo in [false, true] {
                        let o = Organizacao {
                            lista,
                            opcoes_embaixo,
                            pessoas,
                            com_icones: true,
                        };
                        let p = dividir(area, &o, 196.0, true);
                        let todas: Vec<Rect> = [p.lista, p.pessoas]
                            .into_iter()
                            .flatten()
                            .chain([p.opcoes, p.video])
                            .collect();
                        let soma: f32 = todas.iter().map(|r| r.area()).sum();
                        assert!((soma - area.area()).abs() < 1.0, "{o:?}");
                        assert!(p.video.width() > 100.0 && p.video.height() > 100.0, "{o:?}");
                        for r in &todas {
                            assert!(area.expand(0.1).contains_rect(*r), "{o:?}");
                        }
                    }
                }
            }
        }
    }
}
