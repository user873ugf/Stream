//! O editor de temas ("Personalizar"): menus e código que mudam o mesmo rascunho, com prévia de
//! cada mudança e da janela inteira antes de aplicar.
//!
//! O editor nunca usa o tema da pessoa, para sempre dar para voltar atrás.

mod controles;
mod previa;

use std::rc::Rc;

use eframe::egui::{
    self, Align, Color32, Layout, Margin, Rect, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use stream_tema::botoes::Botoes;
use stream_tema::{Cor, Erro, Parte, Pronto, Tela, TipoDeErro, pouco_contraste};

use crate::arquivos;
use crate::temas::{self, Aberto};
use crate::textos::{T, t, tf};
use crate::visual::componentes::{self as c, Botao, Cara};
use crate::visual::icones::Icone;
use crate::visual::{self, Imagem, Visual, atual, caixa, cor};

const EXEMPLO_DE_BOTOES: &str = "change copy-invite {
  text: \"Convidar\";
  icon: estrela;
  place: left;
  order: 1;
}

create tela-toda {
  action: fullscreen;
  text: \"Tela toda\";
}";

/// Passos que dá para desfazer.
const HISTORICO: usize = 50;

pub enum Saida {
    Nada,
    Fechar,
    /// Usar o tema, já salvo com este identificador.
    Aplicar(Aberto, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aba {
    Temas,
    Texto,
    Icones,
    Bordas,
    Fundo,
    Organizacao,
    Estilo,
    Botoes,
}

const ABAS: [(Aba, T, Icone); 8] = [
    (Aba::Temas, T::TemasProntos, Icone::Paleta),
    (Aba::Texto, T::EdTexto, Icone::Texto),
    (Aba::Icones, T::EdIcones, Icone::Estrela),
    (Aba::Bordas, T::EdBordas, Icone::Retangulo),
    (Aba::Fundo, T::EdFundo, Icone::Camadas),
    (Aba::Organizacao, T::Organizacao, Icone::Organizar),
    (Aba::Estilo, T::EdCodigoEstilo, Icone::Arquivo),
    (Aba::Botoes, T::EdCodigoBotoes, Icone::Arquivo),
];

/// Um código sendo escrito e os erros dele.
struct Codigo {
    texto: String,
    erros: Vec<Erro>,
}

/// O que uma janela de escolha de arquivo vai trazer.
enum Esperando {
    Imagem(arquivos::Pedido, Parte),
    Fonte(arquivos::Pedido),
    Tema(arquivos::Pedido),
}

pub struct Editor {
    rascunho: Aberto,
    /// O tema em uso, para comparar.
    usado: Aberto,
    id: String,
    nome: String,
    historico: Vec<Aberto>,
    /// O último controle mexido: arrastar o mesmo conta como um passo só.
    ultimo: Option<egui::Id>,
    aba: Aba,
    /// `None`: a mudança vale para todas as telas.
    vale: Option<Tela>,
    tela: Tela,
    comparar: bool,
    /// De que parte é o texto, a borda e o fundo. No texto, `None` são todos.
    onde_texto: Option<Parte>,
    onde_borda: Parte,
    onde_fundo: Parte,
    qual_icone: Tela,
    estilo: Option<Codigo>,
    botoes: Option<Codigo>,
    esperando: Option<Esperando>,
    fontes: Vec<String>,
    mensagem: Option<(bool, String)>,
    saindo: bool,
    /// Visuais do rascunho e do tema em uso, refeitos quando mudam.
    visual_do_rascunho: Option<(Tela, Rc<Visual>)>,
}

const fn nome_da_tela(tela: Tela) -> T {
    match tela {
        Tela::Start => T::Inicio,
        Tela::Broadcast => T::Transmitir,
        Tela::Watch => T::Assistir,
        Tela::Settings => T::Configuracoes,
    }
}

const fn nome_da_parte(parte: Parte) -> T {
    match parte {
        Parte::Window => T::ParteFundo,
        Parte::Titlebar => T::ParteBarra,
        Parte::Sidebar => T::ParteColuna,
        Parte::Panel => T::PartePainel,
        Parte::Video => T::ParteVideo,
        Parte::Heading => T::ParteTitulos,
        Parte::Text => T::ParteTexto,
        Parte::Button => T::ParteBotoes,
        Parte::Icon => T::EdIcones,
        Parte::Home => T::Organizacao,
    }
}

fn texto_do_erro(e: &Erro) -> String {
    let texto = match &e.tipo {
        TipoDeErro::Grande => t(T::CodigoGrande).to_string(),
        TipoDeErro::FaltaFechar => t(T::CodigoFaltaFechar).into(),
        TipoDeErro::ForaDoLugar(o) => tf(T::CodigoForaDoLugar, &[("nome", o)]),
        TipoDeErro::ParteDesconhecida(o) => tf(T::CodigoParte, &[("nome", o)]),
        TipoDeErro::PropriedadeDesconhecida { parte, nome } => {
            tf(T::CodigoPropriedade, &[("parte", parte), ("nome", nome)])
        }
        TipoDeErro::ValorInvalido { nome, aceita } => {
            tf(T::CodigoValor, &[("nome", nome), ("aceita", aceita)])
        }
        TipoDeErro::AcaoDesconhecida(o) => tf(T::CodigoAcao, &[("nome", o)]),
        TipoDeErro::Protegido(o) => tf(T::CodigoProtegido, &[("nome", o)]),
        TipoDeErro::Demais => t(T::CodigoDemais).into(),
        TipoDeErro::Falta(o) => tf(T::CodigoFalta, &[("nome", o)]),
    };
    tf(T::CodigoLinha, &[("n", &e.linha), ("erro", &texto)])
}

impl Editor {
    pub fn novo(usado: Aberto, id: String) -> Self {
        let nome = temas::salvos()
            .into_iter()
            .find(|(i, _)| *i == id)
            .map_or_else(|| t(T::MeuTema).into(), |(_, n)| n);
        let fontes = stream_tema::familias()
            .iter()
            .map(|f| f.to_string())
            .chain(temas::fontes().into_iter().map(|(n, _)| n))
            .filter(|f| visual::conhecida(f) || f == "system-ui")
            .collect();
        Self {
            rascunho: usado.clone(),
            usado,
            id,
            nome,
            historico: Vec::new(),
            ultimo: None,
            aba: Aba::Temas,
            vale: None,
            tela: Tela::Start,
            comparar: false,
            onde_texto: Some(Parte::Heading),
            onde_borda: Parte::Button,
            onde_fundo: Parte::Window,
            qual_icone: Tela::Broadcast,
            estilo: None,
            botoes: None,
            esperando: None,
            fontes,
            mensagem: None,
            saindo: false,
            visual_do_rascunho: None,
        }
    }

    /// O visual do próprio editor.
    pub fn visual() -> Rc<Visual> {
        thread_local! {
            static PADRAO: Rc<Visual> = Rc::new(visual::padrao(Tela::Settings));
        }
        PADRAO.with(Rc::clone)
    }

    fn mudou(&self) -> bool {
        self.rascunho.tema != self.usado.tema || !mesma_imagem(&self.rascunho, &self.usado)
    }

    /// Troca o rascunho e guarda o anterior para desfazer.
    fn trocar(&mut self, novo: Aberto, controle: Option<egui::Id>) {
        if novo.tema == self.rascunho.tema && mesma_imagem(&novo, &self.rascunho) {
            return;
        }
        if controle.is_none() || controle != self.ultimo {
            if self.historico.len() >= HISTORICO {
                self.historico.remove(0);
            }
            self.historico.push(self.rascunho.clone());
        }
        self.ultimo = controle;
        self.rascunho = novo;
        self.renovar();
    }

    fn renovar(&mut self) {
        self.comparar = false;
        self.mensagem = None;
        self.visual_do_rascunho = None;
        // Os códigos seguem os menus, menos o que está aberto sendo escrito.
        if self.aba != Aba::Estilo {
            self.estilo = None;
        }
        if self.aba != Aba::Botoes {
            self.botoes = None;
        }
    }

    fn desfazer(&mut self) {
        if let Some(antes) = self.historico.pop() {
            self.rascunho = antes;
            self.ultimo = None;
            self.renovar();
            self.estilo = None;
            self.botoes = None;
        }
    }

    /// Muda propriedades de uma parte, na tela escolhida em "Vale para".
    fn mudar(&mut self, controle: egui::Id, mudancas: &[(Parte, &str, String)]) {
        let mut novo = self.rascunho.clone();
        for (parte, propriedade, valor) in mudancas {
            let seletor = stream_tema::Seletor {
                // A tela inicial já é uma só.
                tela: self.vale.filter(|_| *parte != Parte::Home),
                parte: *parte,
            };
            novo.tema.estilo.definir(seletor, propriedade, valor);
        }
        self.trocar(novo, Some(controle));
    }

    fn visual_da_previa(&mut self) -> Rc<Visual> {
        if self.comparar {
            return Rc::new(self.usado.visual(self.tela));
        }
        match &self.visual_do_rascunho {
            Some((tela, v)) if *tela == self.tela => Rc::clone(v),
            _ => {
                let v = Rc::new(self.rascunho.visual(self.tela));
                self.visual_do_rascunho = Some((self.tela, Rc::clone(&v)));
                v
            }
        }
    }

    fn receber_arquivo(&mut self, ctx: &egui::Context) {
        let pedido = match &self.esperando {
            Some(Esperando::Imagem(p, _) | Esperando::Fonte(p) | Esperando::Tema(p)) => p,
            None => return,
        };
        let Some(resposta) = pedido.pronto() else {
            return;
        };
        let Some(esperando) = self.esperando.take() else {
            return;
        };
        let Some(escolhido) = resposta else { return };
        let ruim = |editor: &mut Self, texto: T| {
            editor.mensagem = Some((false, t(texto).into()));
        };
        match esperando {
            Esperando::Imagem(_, parte) => match escolhido.dados.and_then(temas::ler_imagem) {
                Some(imagem) => {
                    let mut novo = self.rascunho.clone();
                    novo.imagem = Some(Rc::new(Imagem::nova(imagem)));
                    novo.tema.estilo.definir(
                        stream_tema::Seletor {
                            tela: self.vale,
                            parte,
                        },
                        "background",
                        "url(imagem)",
                    );
                    self.trocar(novo, None);
                }
                None => ruim(self, T::ImagemRuim),
            },
            Esperando::Fonte(_) => {
                let nome = escolhido
                    .dados
                    .and_then(|d| temas::guardar_fonte(&escolhido.nome, &d));
                match nome {
                    Some(nome) => {
                        ctx.set_fonts(visual::definicoes(&temas::fontes()));
                        if !self.fontes.contains(&nome) {
                            self.fontes.push(nome.clone());
                        }
                        self.usar_fonte(&nome);
                    }
                    None => ruim(self, T::FonteRuim),
                }
            }
            Esperando::Tema(_) => match escolhido.dados.as_deref().and_then(temas::importar) {
                Some((nome, novo)) => {
                    self.trocar(novo, None);
                    self.estilo = None;
                    self.botoes = None;
                    self.id = String::new();
                    if !nome.is_empty() {
                        self.nome = nome;
                    }
                    self.mensagem = Some((true, t(T::TemaImportado).into()));
                }
                None => ruim(self, T::TemaRuim),
            },
        }
    }

    fn usar_fonte(&mut self, nome: &str) {
        let partes = controles::partes_do_texto(self.onde_texto);
        let mudancas: Vec<_> = partes
            .iter()
            .map(|p| (*p, "font-family", nome.to_string()))
            .collect();
        self.mudar(egui::Id::unique("font-family"), &mudancas);
    }

    pub fn ui(&mut self, ui: &mut Ui) -> Saida {
        let ctx = ui.ctx().clone();
        self.receber_arquivo(&ctx);
        let desfazer = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
        // Dentro de um campo, o Ctrl+Z é do próprio campo.
        if !ctx.egui_wants_keyboard_input() && ctx.input_mut(|i| i.consume_shortcut(&desfazer)) {
            self.desfazer();
        }
        let area = ui.max_rect().shrink2(vec2(20.0, 0.0));
        let topo = area.with_max_y(area.top() + 52.0);
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("topo do editor")
                .max_rect(topo)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let mut saida = self.topo(&mut filho);
        let corpo = area
            .with_min_y(topo.bottom() + 6.0)
            .with_max_y(area.bottom() - 16.0);
        let v = atual();
        caixa(ui.painter(), corpo, &v.e.panel, &v);
        let estreita = area.width() < 1000.0;
        let abas = corpo.with_max_x(corpo.left() + if estreita { 60.0 } else { 200.0 });
        let menus = Rect::from_min_max(
            pos2(abas.right(), corpo.top()),
            pos2(
                abas.right() + (corpo.width() * 0.36).clamp(230.0, 380.0),
                corpo.bottom(),
            ),
        );
        let previas = corpo.with_min_x(menus.right());
        let linha = Stroke::new(1.0, v.linha());
        ui.painter().vline(abas.right(), corpo.y_range(), linha);
        ui.painter().vline(menus.right(), corpo.y_range(), linha);
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("abas do editor")
                .max_rect(abas.shrink(10.0)),
        );
        filho.spacing_mut().item_spacing.y = 3.0;
        for (aba, nome, icone) in ABAS {
            let largura = filho.available_width();
            let botao = if estreita {
                Botao::icone(icone, t(nome))
            } else {
                Botao::novo(t(nome)).com_icone(icone).a_esquerda()
            };
            if botao
                .cara(Cara::Leve)
                .selecionado(self.aba == aba)
                .minimo(vec2(largura, 36.0))
                .mostrar(&mut filho)
                .clicked()
            {
                self.aba = aba;
                if aba == Aba::Botoes && !matches!(self.tela, Tela::Broadcast | Tela::Watch) {
                    self.tela = Tela::Broadcast;
                }
                self.ultimo = None;
            }
        }
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt(("menus do editor", self.aba as u8))
                .max_rect(menus.shrink2(vec2(16.0, 12.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        filho.set_clip_rect(menus);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut filho, |ui| {
                ui.set_max_width(menus.width() - 44.0);
                self.menus(ui);
            });
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("previas")
                .max_rect(previas.shrink2(vec2(18.0, 12.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        filho.set_clip_rect(previas);
        self.previas(&mut filho);
        if self.saindo {
            let (sair, fora) = c::dialogo(&ctx, "sair do editor", 420.0, |ui| {
                c::subtitulo(ui, t(T::SairSemAplicar));
                c::apoio(ui, t(T::SairSemAplicarExplica));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if c::botao(ui, t(T::ContinuarEditando)).clicked() {
                        self.saindo = false;
                    }
                    Botao::novo(t(T::SairMesmo))
                        .cara(Cara::Perigo)
                        .mostrar(ui)
                        .clicked()
                })
                .inner
            });
            if sair {
                saida = Saida::Fechar;
            } else if fora {
                self.saindo = false;
            }
        }
        saida
    }

    fn topo(&mut self, ui: &mut Ui) -> Saida {
        let mut saida = Saida::Nada;
        let estreita = ui.available_width() < 900.0;
        if Botao::icone(Icone::Voltar, t(T::Voltar))
            .cara(Cara::Leve)
            .mostrar(ui)
            .clicked()
        {
            if self.mudou() {
                self.saindo = true;
            } else {
                saida = Saida::Fechar;
            }
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.nome)
                .desired_width(if estreita { 110.0 } else { 180.0 })
                .margin(Margin::symmetric(12, 8))
                .char_limit(40)
                .hint_text(t(T::NomeDoTema)),
        );
        if let Some((bom, texto)) = &self.mensagem {
            let v = atual();
            c::numa_linha(
                ui,
                texto,
                &v.e.text,
                v.e.text.tamanho,
                if *bom { v.certo() } else { v.alerta() },
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if Botao::novo(t(T::Aplicar))
                .cara(Cara::Primario)
                .ativo(self.mudou())
                .mostrar(ui)
                .clicked()
                && let Some(id) = self.guardar(Some(self.id.clone()))
            {
                self.usado = self.rascunho.clone();
                self.mensagem = Some((true, t(T::TemaAplicado).into()));
                saida = Saida::Aplicar(self.rascunho.clone(), id);
            }
            let acao = |ui: &mut Ui, icone: Icone, nome: T, ativo: bool| {
                let botao = if estreita || nome == T::Desfazer {
                    Botao::icone(icone, t(nome))
                } else {
                    Botao::novo(t(nome))
                };
                botao.ativo(ativo).mostrar(ui).clicked()
            };
            if acao(ui, Icone::Mais, T::SalvarComoNovo, true) && self.guardar(None).is_some() {
                self.mensagem = Some((true, t(T::TemaSalvo).into()));
            }
            if acao(ui, Icone::Limpar, T::VoltarAoPadrao, true) {
                self.trocar(Aberto::pronto(Pronto::Escuro), None);
                self.estilo = None;
                self.botoes = None;
            }
            if acao(ui, Icone::Desfazer, T::Desfazer, !self.historico.is_empty()) {
                self.desfazer();
            }
        });
        saida
    }

    /// Salva o rascunho. Com o tema em uso sendo da pessoa, grava nele; senão, cria outro.
    fn guardar(&mut self, id: Option<String>) -> Option<String> {
        let nome = match temas::nome_limpo(&self.nome) {
            n if n.is_empty() => t(T::MeuTema).to_string(),
            n => n,
        };
        let novo = temas::salvar(id.as_deref(), &nome, &self.rascunho);
        match &novo {
            Some(id) => self.id.clone_from(id),
            None => self.mensagem = Some((false, t(T::TemaNaoSalvo).into())),
        }
        novo
    }

    fn menus(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
        if !matches!(self.aba, Aba::Temas | Aba::Estilo | Aba::Botoes) {
            self.vale_para(ui);
        }
        match self.aba {
            Aba::Temas => self.temas(ui),
            Aba::Texto => self.menu_de_texto(ui),
            Aba::Icones => self.menu_de_icones(ui),
            Aba::Bordas => self.menu_de_bordas(ui),
            Aba::Fundo => self.menu_de_fundo(ui),
            Aba::Organizacao => self.menu_de_organizacao(ui),
            Aba::Estilo => self.codigo_de_estilo(ui),
            Aba::Botoes => self.codigo_de_botoes(ui),
        }
    }

    fn vale_para(&mut self, ui: &mut Ui) {
        let nome = |v: Option<Tela>| t(v.map_or(T::TodasAsTelas, nome_da_tela));
        let largura = ui.available_width();
        let mut novo = self.vale;
        c::seletor(ui, t(T::ValePara), nome(self.vale), largura, |ui| {
            for opcao in std::iter::once(None).chain(Tela::TODAS.map(Some)) {
                if c::item(ui, nome(opcao), self.vale == opcao).clicked() {
                    novo = opcao;
                }
            }
        });
        if novo != self.vale {
            self.vale = novo;
            self.ultimo = None;
            if let Some(tela) = novo {
                self.tela = tela;
            }
        }
        if let Some(tela) = self.vale
            && self.rascunho.tema.estilo.tem_da_tela(tela)
            && c::botao(ui, t(T::SeguirOGeral)).clicked()
        {
            let mut novo = self.rascunho.clone();
            novo.tema.estilo.limpar_tela(tela);
            self.trocar(novo, None);
        }
    }

    fn temas(&mut self, ui: &mut Ui) {
        let mut novo = None;
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for p in Pronto::TODOS {
                let aberto = Aberto::pronto(p);
                let marcado = aberto.tema == self.rascunho.tema;
                let nome = t(crate::configuracoes::nome_do_tema(p));
                if crate::configuracoes::amostra(ui, &aberto, nome, marcado) {
                    novo = Some(aberto);
                }
            }
        });
        if let Some(mut novo) = novo {
            // A imagem escolhida continua à mão para os temas que usam uma.
            novo.imagem.clone_from(&self.rascunho.imagem);
            self.trocar(novo, None);
        }
        ui.add_space(6.0);
        c::apoio(ui, t(T::TrocarTemas));
        ui.horizontal_wrapped(|ui| {
            if c::botao(ui, t(T::ImportarTema)).clicked() {
                self.esperando = Some(Esperando::Tema(arquivos::Pedido::abrir(
                    ui.ctx(),
                    "Stream",
                    &["json"],
                    3 * stream_tema::MAXIMO_DO_CODIGO,
                )));
            }
            if c::botao(ui, t(T::ExportarTema)).clicked() {
                arquivos::salvar(
                    "tema-stream.json".into(),
                    "json",
                    temas::exportar(&self.nome, &self.rascunho.tema),
                );
            }
        });
        c::apoio(ui, t(T::ExportarExplica));
    }

    fn codigo_de_estilo(&mut self, ui: &mut Ui) {
        c::apoio(ui, t(T::CodigoEstiloExplica));
        let escrito = &self.rascunho.tema.estilo;
        let codigo = self.estilo.get_or_insert_with(|| Codigo {
            texto: escrito.escrever(),
            erros: Vec::new(),
        });
        if campo_de_codigo(ui, codigo) {
            // Sempre por cima do tema padrão: apagar uma linha desfaz o que ela dizia.
            let (folha, erros) = temas::folha_padrao().ler_por_cima(&codigo.texto);
            codigo.erros = erros;
            let mut novo = self.rascunho.clone();
            novo.tema.estilo = folha;
            self.trocar(novo, Some(egui::Id::unique("codigo de estilo")));
        }
    }

    fn codigo_de_botoes(&mut self, ui: &mut Ui) {
        c::apoio(ui, t(T::CodigoBotoesExplica));
        let escrito = &self.rascunho.tema.botoes;
        let codigo = self.botoes.get_or_insert_with(|| Codigo {
            texto: escrito.escrever(),
            erros: Vec::new(),
        });
        if campo_de_codigo(ui, codigo) {
            let (botoes, erros): (Botoes, _) = Botoes::ler(&codigo.texto);
            codigo.erros = erros;
            let mut novo = self.rascunho.clone();
            novo.tema.botoes = botoes;
            self.trocar(novo, Some(egui::Id::unique("codigo de botoes")));
        }
        c::apoio(ui, t(T::CodigoBotoesExemplo));
        let v = atual();
        ui.add(
            egui::Label::new(
                egui::RichText::new(EXEMPLO_DE_BOTOES)
                    .monospace()
                    .color(v.apagado()),
            )
            .selectable(true),
        );
        let acoes = stream_tema::botoes::Acao::TODAS
            .iter()
            .filter(|a| !a.protegida())
            .map(|a| a.nome())
            .collect::<Vec<_>>()
            .join(", ");
        c::apoio(ui, &tf(T::AcoesDisponiveis, &[("acoes", &acoes)]));
        c::apoio(ui, t(T::BotoesProtegidos));
    }

    fn previas(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let visual = self.visual_da_previa();
        let parte = match self.aba {
            Aba::Texto => self.onde_texto.unwrap_or(Parte::Text),
            Aba::Bordas => self.onde_borda,
            Aba::Fundo => self.onde_fundo,
            Aba::Icones => Parte::Icon,
            Aba::Organizacao => Parte::Home,
            Aba::Temas | Aba::Estilo | Aba::Botoes => Parte::Button,
        };
        let uma_parte = !matches!(self.aba, Aba::Temas | Aba::Estilo | Aba::Botoes);
        let largura = ui.available_width();
        if uma_parte && ui.available_height() > 420.0 {
            c::texto(
                ui,
                &format!("{} {}", t(T::SoOQueMuda), t(nome_da_parte(parte))),
            );
            let (area, _) = ui.allocate_exact_size(vec2(largura, 130.0), egui::Sense::hover());
            previa::parte(ui, area, parte, &visual);
        }
        ui.horizontal_wrapped(|ui| {
            c::texto(ui, t(T::NoGeral));
            for tela in Tela::TODAS {
                if Botao::novo(t(nome_da_tela(tela)))
                    .cara(Cara::Leve)
                    .selecionado(self.tela == tela)
                    .minimo(vec2(0.0, 30.0))
                    .mostrar(ui)
                    .clicked()
                {
                    self.tela = tela;
                    if self.vale.is_some() {
                        self.vale = Some(tela);
                    }
                }
            }
            if Botao::novo(t(if self.comparar {
                T::ComoEstaHoje
            } else {
                T::Comparar
            }))
            .com_icone(Icone::Olho)
            .selecionado(self.comparar)
            .minimo(vec2(0.0, 30.0))
            .mostrar(ui)
            .clicked()
            {
                self.comparar = !self.comparar;
            }
        });
        let baixos = pouco_contraste(&visual.e);
        let aviso = if baixos.is_empty() { 0.0 } else { 44.0 };
        let area = ui
            .available_rect_before_wrap()
            .with_max_y(ui.max_rect().bottom() - aviso);
        // Na proporção de uma janela, para a prévia não enganar.
        let area = crate::transmitir::encaixar(area, vec2(820.0, 572.0).max(area.size() * 0.6));
        previa::janela(ui, area, self.tela, &visual);
        if !baixos.is_empty() {
            let partes = baixos
                .iter()
                .map(|p| t(nome_da_parte(*p)))
                .collect::<Vec<_>>()
                .join(", ");
            let mut filho = ui.new_child(
                UiBuilder::new().id_salt("contraste").max_rect(
                    ui.max_rect()
                        .with_min_y(ui.max_rect().bottom() - aviso + 6.0),
                ),
            );
            c::alerta(&mut filho, &tf(T::PoucoContraste, &[("partes", &partes)]));
        }
    }
}

fn mesma_imagem(a: &Aberto, b: &Aberto) -> bool {
    match (&a.imagem, &b.imagem) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// Campo de código com os erros embaixo. Devolve `true` se o texto mudou.
fn campo_de_codigo(ui: &mut Ui, codigo: &mut Codigo) -> bool {
    let altura = (ui.available_height() * 0.6).clamp(180.0, 460.0);
    let mudou = egui::ScrollArea::vertical()
        .id_salt("codigo")
        .max_height(altura)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut codigo.texto)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(14)
                    .margin(Margin::symmetric(10, 8))
                    .char_limit(stream_tema::MAXIMO_DO_CODIGO),
            )
            .changed()
        })
        .inner;
    let v = atual();
    if codigo.erros.is_empty() {
        c::letreiro(
            ui,
            t(T::CodigoCerto),
            &v.e.text,
            v.e.text.tamanho,
            v.certo(),
        );
    }
    for erro in codigo.erros.iter().take(4) {
        c::alerta(ui, &texto_do_erro(erro));
    }
    if codigo.erros.len() > 4 {
        c::apoio(ui, &tf(T::MaisErros, &[("n", &(codigo.erros.len() - 4))]));
    }
    mudou
}

/// Botão com a cor, que abre o seletor, e o código dela para escrever. Devolve a cor nova.
pub fn escolher_cor(ui: &mut Ui, nome: &str, agora: Cor, transparencia: bool) -> Option<Cor> {
    let mut nova = None;
    ui.push_id(nome, |ui| {
        ui.horizontal(|ui| {
            let mut c = cor(agora);
            let modo = if transparencia {
                egui::color_picker::Alpha::OnlyBlend
            } else {
                egui::color_picker::Alpha::Opaque
            };
            let resposta = egui::color_picker::color_edit_button_srgba(ui, &mut c, modo);
            ui.painter().rect_stroke(
                resposta.rect,
                6,
                Stroke::new(1.0, atual().linha()),
                StrokeKind::Outside,
            );
            if resposta.changed() {
                nova = Some(Cor(c.to_srgba_unmultiplied()));
            }
            // O texto em edição fica guardado: "#ff" ainda não é uma cor.
            let guarda = ui.scope_id().with("escrito");
            let mut texto: String = ui
                .data(|d| d.get_temp(guarda))
                .unwrap_or_else(|| agora.escrever());
            let campo = ui.add(
                egui::TextEdit::singleline(&mut texto)
                    .desired_width(84.0)
                    .char_limit(9)
                    .font(egui::TextStyle::Monospace),
            );
            if campo.changed()
                && let Some(lida) = Cor::ler(&texto)
            {
                nova = Some(lida);
            }
            if campo.has_focus() {
                ui.data_mut(|d| d.insert_temp(guarda, texto));
            } else {
                ui.data_mut(|d| d.remove::<String>(guarda));
            }
        });
    });
    nova.filter(|n| *n != agora)
}

/// Fundo escuro neutro, atrás das prévias.
fn atras(ui: &Ui, area: Rect) {
    ui.painter()
        .rect_filled(area, 12, Color32::from_rgb(0x16, 0x16, 0x18));
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn o_exemplo_de_botoes_funciona() {
        let (botoes, erros) = Botoes::ler(EXEMPLO_DE_BOTOES);
        assert_eq!(erros, []);
        assert_eq!((botoes.mudados.len(), botoes.criados.len()), (1, 1));
    }
}
