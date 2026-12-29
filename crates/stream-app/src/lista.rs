//! A lista do que dá para transmitir, relida sozinha numa thread própria.
//!
//! A leitura consulta o sistema (e, na primeira vez que um programa aparece, o ícone dele), por
//! isso nunca acontece na thread da interface. A ordem e os nomes não mudam enquanto a janela
//! existir: quem já estava fica no lugar e quem chega vai para o fim.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use stream_audio::AppComSom;
use stream_capture::{ErroCaptura, Fonte, FonteId, Icone};

use crate::textos::{T, t, tf};

/// De quanto em quanto tempo reler, escolhendo e já ao vivo.
const ESCOLHENDO: Duration = Duration::from_secs(2);
const AO_VIVO: Duration = Duration::from_secs(5);

struct Leitura {
    fontes: Result<Vec<Fonte>, ErroCaptura>,
    apps: Vec<AppComSom>,
    icones: Vec<(FonteId, Option<Icone>)>,
}

/// Uma linha da lista.
#[derive(Clone)]
pub struct Item {
    pub fonte: Fonte,
    /// 1 para a primeira janela de um programa, 2 para a segunda...
    pub numero: usize,
}

impl Item {
    pub fn nome(&self) -> String {
        if self.fonte.e_escolha_do_sistema() {
            return t(T::EscolherTela).into();
        }
        match self.fonte.id {
            FonteId::Monitor(_) => tf(T::TelaNumero, &[("n", &self.numero)]),
            FonteId::Janela(_) if self.numero > 1 => {
                format!("{} {}", self.fonte.aplicativo, self.numero)
            }
            FonteId::Janela(_) => self.fonte.aplicativo.clone(),
        }
    }

    /// O que aparece com o mouse em cima: o título da janela ou os dados do monitor.
    pub fn dica(&self) -> String {
        let mut partes = Vec::new();
        if !self.fonte.titulo.is_empty() && self.fonte.titulo != self.fonte.aplicativo {
            partes.push(self.fonte.titulo.clone());
        }
        if let Some((l, a)) = self.fonte.tamanho {
            partes.push(format!("{l} × {a}"));
        }
        partes.join(" · ")
    }

    pub fn e_tela(&self) -> bool {
        matches!(self.fonte.id, FonteId::Monitor(_))
    }
}

pub struct Lista {
    pedir: Sender<()>,
    receber: Receiver<Leitura>,
    lendo: bool,
    ultima: Option<Instant>,
    pub itens: Vec<Item>,
    pub apps: Vec<AppComSom>,
    pub erro: Option<ErroCaptura>,
    icones: HashMap<FonteId, egui::TextureHandle>,
}

/// Junta a leitura nova à lista: quem continua fica onde estava, com o mesmo número.
fn juntar(antes: &[Item], fontes: Vec<Fonte>) -> Vec<Item> {
    let mut novas = fontes;
    let mut itens: Vec<Item> = antes
        .iter()
        .filter_map(|item| {
            let i = novas.iter().position(|f| f.id == item.fonte.id)?;
            let fonte = novas.remove(i);
            // O mesmo número de janela com outro programa é outra janela.
            if fonte.aplicativo != item.fonte.aplicativo {
                novas.insert(i, fonte);
                return None;
            }
            Some(Item {
                fonte,
                numero: item.numero,
            })
        })
        .collect();
    for fonte in novas {
        let usados: HashSet<usize> = itens
            .iter()
            .filter(|i| {
                i.fonte.aplicativo == fonte.aplicativo
                    && matches!(i.fonte.id, FonteId::Monitor(_))
                        == matches!(fonte.id, FonteId::Monitor(_))
            })
            .map(|i| i.numero)
            .collect();
        let numero = (1..).find(|n| !usados.contains(n)).unwrap_or(1);
        itens.push(Item { fonte, numero });
    }
    itens
}

impl Lista {
    pub fn nova(ctx: &egui::Context) -> Self {
        let (pedir, pedidos) = mpsc::channel::<()>();
        let (mandar, receber) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("lista".into())
            .spawn(move || {
                let mut com_icone = HashSet::new();
                while pedidos.recv().is_ok() {
                    let fontes = stream_capture::listar_fontes();
                    let ids: HashSet<FonteId> = fontes.iter().flatten().map(|f| f.id).collect();
                    com_icone.retain(|id| ids.contains(id));
                    let icones = ids
                        .iter()
                        .filter(|id| com_icone.insert(**id))
                        .map(|id| (*id, stream_capture::icone(*id)))
                        .collect();
                    let leitura = Leitura {
                        fontes,
                        apps: stream_audio::listar_aplicativos().unwrap_or_default(),
                        icones,
                    };
                    if mandar.send(leitura).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok();
        Self {
            pedir,
            receber,
            lendo: false,
            ultima: None,
            itens: Vec::new(),
            apps: Vec::new(),
            erro: None,
            icones: HashMap::new(),
        }
    }

    /// Já leu ao menos uma vez.
    pub fn pronta(&self) -> bool {
        self.ultima.is_some() && (!self.itens.is_empty() || !self.lendo)
    }

    /// Chamada a cada desenho da tela: com o app minimizado ninguém chama, e a leitura para.
    pub fn atualizar(&mut self, ctx: &egui::Context, ao_vivo: bool) {
        while let Ok(leitura) = self.receber.try_recv() {
            self.lendo = false;
            self.apps = leitura.apps;
            match leitura.fontes {
                Ok(fontes) => {
                    self.erro = None;
                    self.itens = juntar(&self.itens, fontes);
                }
                Err(e) => {
                    self.erro = Some(e);
                    self.itens.clear();
                }
            }
            for (id, icone) in leitura.icones {
                if let Some(i) = icone {
                    let imagem = egui::ColorImage::from_rgba_unmultiplied(
                        [i.largura as usize, i.altura as usize],
                        &i.rgba,
                    );
                    let textura = ctx.load_texture("icone", imagem, egui::TextureOptions::LINEAR);
                    self.icones.insert(id, textura);
                }
            }
            self.icones
                .retain(|id, _| self.itens.iter().any(|i| i.fonte.id == *id));
        }
        let intervalo = if ao_vivo { AO_VIVO } else { ESCOLHENDO };
        let passou = self.ultima.map_or(intervalo, |u| u.elapsed());
        if !self.lendo && passou >= intervalo {
            self.ultima = Some(Instant::now());
            self.lendo = self.pedir.send(()).is_ok();
        }
        ctx.request_repaint_after(
            intervalo
                .saturating_sub(passou)
                .max(Duration::from_millis(50)),
        );
    }

    pub fn icone(&self, id: FonteId) -> Option<&egui::TextureHandle> {
        self.icones.get(&id)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn janela(id: isize, app: &str) -> Fonte {
        Fonte {
            id: FonteId::Janela(id),
            titulo: "t".into(),
            aplicativo: app.into(),
            minimizada: false,
            tamanho: None,
            principal: false,
        }
    }

    fn nomes(itens: &[Item]) -> Vec<String> {
        itens.iter().map(Item::nome).collect()
    }

    #[test]
    fn ordem_e_numeros_nao_mudam() {
        let a = juntar(
            &[],
            vec![janela(1, "Brave"), janela(2, "Brave"), janela(3, "OBS")],
        );
        assert_eq!(nomes(&a), ["Brave", "Brave 2", "OBS"]);
        // O sistema devolve noutra ordem e uma janela nova; a primeira do Brave fechou.
        let b = juntar(
            &a,
            vec![janela(9, "Mapas"), janela(3, "OBS"), janela(2, "Brave")],
        );
        assert_eq!(nomes(&b), ["Brave 2", "OBS", "Mapas"]);
        // O número livre volta a ser usado.
        let c = juntar(&b, vec![janela(2, "Brave"), janela(4, "Brave")]);
        assert_eq!(nomes(&c), ["Brave 2", "Brave"]);
    }
}
