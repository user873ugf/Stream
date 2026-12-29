//! Os sons de aviso: qual toca em cada momento, os arquivos da pessoa e o volume.
//!
//! Cada app toca os próprios sons, só na caixa de som deste PC. Eles nunca vão na transmissão: a
//! captura do som do PC deixa o Stream de fora e, onde o sistema não permite isso, quem
//! transmite fica sem os avisos enquanto o som do PC inteiro está no ar.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use stream_audio::{Amostras, Avisador, ErroDoSom, Pronto};
use stream_net::Acontecimento;

use crate::textos::T;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aviso {
    Inicio,
    Pedido,
    Aceito,
    Entrou,
    Saiu,
    Fim,
}

impl Aviso {
    pub const TODOS: [Aviso; 6] = [
        Aviso::Inicio,
        Aviso::Pedido,
        Aviso::Aceito,
        Aviso::Entrou,
        Aviso::Saiu,
        Aviso::Fim,
    ];

    pub const fn nome(self) -> T {
        match self {
            Aviso::Inicio => T::SomInicio,
            Aviso::Pedido => T::SomPedido,
            Aviso::Aceito => T::SomAceito,
            Aviso::Entrou => T::SomEntrou,
            Aviso::Saiu => T::SomSaiu,
            Aviso::Fim => T::SomFim,
        }
    }

    const fn padrao(self) -> Pronto {
        match self {
            Aviso::Inicio => Pronto::Sino,
            Aviso::Pedido => Pronto::Toque,
            Aviso::Aceito => Pronto::Harpa,
            Aviso::Entrou => Pronto::Gota,
            Aviso::Saiu => Pronto::Madeira,
            Aviso::Fim => Pronto::Suave,
        }
    }

    const fn arquivo(self) -> &'static str {
        match self {
            Aviso::Inicio => "inicio",
            Aviso::Pedido => "pedido",
            Aviso::Aceito => "aceito",
            Aviso::Entrou => "entrou",
            Aviso::Saiu => "saiu",
            Aviso::Fim => "fim",
        }
    }

    pub fn do_acontecimento(a: &Acontecimento) -> Self {
        match a {
            Acontecimento::Pedido(_) => Aviso::Pedido,
            Acontecimento::Aceito => Aviso::Aceito,
            Acontecimento::Entrou(_) => Aviso::Entrou,
            Acontecimento::Saiu(_) => Aviso::Saiu,
        }
    }
}

/// O som escolhido para um aviso.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Escolha {
    Nenhum,
    /// O nome de um dos que vêm no app.
    Pronto(String),
    /// Um arquivo da pessoa, copiado para a pasta do app. Guarda o nome original.
    Arquivo(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sons {
    pub ligados: bool,
    /// 0 a 100.
    pub volume: u8,
    pub escolhas: BTreeMap<Aviso, Escolha>,
}

impl Default for Sons {
    fn default() -> Self {
        Self {
            ligados: true,
            volume: 70,
            escolhas: BTreeMap::new(),
        }
    }
}

impl Sons {
    pub fn escolha(&self, aviso: Aviso) -> Escolha {
        self.escolhas
            .get(&aviso)
            .cloned()
            .unwrap_or_else(|| Escolha::Pronto(aviso.padrao().id().into()))
    }
}

pub const fn nome_do_pronto(p: Pronto) -> T {
    match p {
        Pronto::Sino => T::SomSino,
        Pronto::Toque => T::SomToque,
        Pronto::Harpa => T::SomHarpa,
        Pronto::Gota => T::SomGota,
        Pronto::Madeira => T::SomMadeira,
        Pronto::Suave => T::SomSuave,
        Pronto::Digital => T::SomDigital,
    }
}

pub const fn texto_do_erro(e: ErroDoSom) -> T {
    match e {
        ErroDoSom::Grande => T::SomGrande,
        ErroDoSom::Longo => T::SomLongo,
        ErroDoSom::Formato => T::SomFormato,
    }
}

fn caminho(aviso: Aviso) -> Option<PathBuf> {
    Some(
        crate::perfil::pasta()?
            .join("sons")
            .join(format!("{}.som", aviso.arquivo())),
    )
}

/// Toca os avisos. Os sons já abertos ficam na memória.
#[derive(Default)]
pub struct Tocador {
    avisador: Avisador,
    abertos: HashMap<Aviso, (Escolha, Option<Amostras>)>,
    /// A captura de som em andamento levaria os avisos junto.
    calado: Cell<bool>,
}

impl Tocador {
    pub fn calar_enquanto(&self, sim: bool) {
        if sim && !self.calado.replace(sim) {
            self.avisador.calar();
        }
        self.calado.set(sim);
    }

    pub fn tocar(&mut self, sons: &Sons, aviso: Aviso) {
        if sons.ligados {
            self.ouvir(sons, aviso);
        }
    }

    /// Toca mesmo com os avisos desligados (o botão de ouvir das Configurações).
    pub fn ouvir(&mut self, sons: &Sons, aviso: Aviso) {
        if self.calado.get() || sons.volume == 0 {
            return;
        }
        let escolha = sons.escolha(aviso);
        if self.abertos.get(&aviso).is_none_or(|(e, _)| *e != escolha) {
            let amostras = match &escolha {
                Escolha::Nenhum => None,
                Escolha::Pronto(id) => Some(
                    Pronto::de_id(id)
                        .unwrap_or_else(|| aviso.padrao())
                        .amostras(),
                ),
                // Conferido de novo: o arquivo pode ter mudado no disco.
                Escolha::Arquivo(_) => caminho(aviso)
                    .and_then(|c| crate::arquivos::ler_com_limite(&c, stream_audio::MAXIMO_BYTES))
                    .and_then(|d| stream_audio::ler_arquivo(d).ok())
                    .or_else(|| Some(aviso.padrao().amostras())),
            };
            self.abertos.insert(aviso, (escolha, amostras));
        }
        if let Some((_, Some(amostras))) = self.abertos.get(&aviso) {
            self.avisador
                .tocar(amostras, f32::from(sons.volume.min(100)) / 100.0);
        }
    }

    /// Confere um arquivo e guarda a cópia dele para um aviso.
    pub fn guardar_arquivo(&mut self, aviso: Aviso, dados: Vec<u8>) -> Result<(), ErroDoSom> {
        stream_audio::ler_arquivo(dados.clone())?;
        let gravou = caminho(aviso).is_some_and(|c| {
            c.parent()
                .is_some_and(|p| std::fs::create_dir_all(p).is_ok())
                && crate::chave::gravar(&c, &dados, true).is_ok()
        });
        self.abertos.remove(&aviso);
        if gravou {
            Ok(())
        } else {
            Err(ErroDoSom::Formato)
        }
    }
}
