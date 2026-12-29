//! O tema em uso e os que a pessoa salvou, na pasta `temas` do perfil.
//!
//! Um tema salvo é um `.json` com o nome e os dois códigos (estilo e botões) e, se houver, uma
//! imagem `.png`. Tudo é conferido de novo ao abrir: o arquivo pode ter vindo de outra pessoa.

use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;

use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use serde::{Deserialize, Serialize};
use stream_tema::botoes::Botoes;
use stream_tema::{Folha, Pronto, Tela, Tema};

use crate::arquivos::ler_com_limite;
use crate::visual::{self, Imagem, Visual};

/// Maior imagem de fundo aceita.
pub const MAXIMO_DA_IMAGEM: usize = 15 * 1024 * 1024;
/// Lado maior da imagem guardada; as maiores são reduzidas.
const LADO_DA_IMAGEM: u32 = 2560;
/// Temas e fontes salvos, no máximo.
const MAXIMO_DE_ARQUIVOS: usize = 100;
/// Começo do nome dos temas da pessoa na configuração (`meu:3`).
const MEU: &str = "meu:";

/// Um tema pronto para usar, com a imagem aberta.
#[derive(Clone, Default)]
pub struct Aberto {
    pub tema: Tema,
    pub imagem: Option<Rc<Imagem>>,
}

impl Aberto {
    pub fn pronto(p: Pronto) -> Self {
        Self {
            tema: Tema {
                estilo: p.folha(),
                botoes: Botoes::default(),
            },
            imagem: None,
        }
    }

    pub fn visual(&self, tela: Tela) -> Visual {
        let mut v = Visual::novo(&self.tema.estilo, tela, self.imagem.clone());
        v.botoes = Rc::new(self.tema.botoes.clone());
        v
    }
}

#[derive(Serialize, Deserialize)]
struct NoDisco {
    nome: String,
    estilo: String,
    botoes: String,
}

fn pasta(nome: &str) -> Option<PathBuf> {
    Some(crate::perfil::pasta()?.join(nome))
}

/// O número de um tema da pessoa. Só dígitos: o nome nunca vira caminho.
fn numero(id: &str) -> Option<u32> {
    id.strip_prefix(MEU)?.parse().ok()
}

fn ler_do_disco(n: u32) -> Option<NoDisco> {
    let dados = ler_com_limite(
        &pasta("temas")?.join(format!("{n}.json")),
        3 * stream_tema::MAXIMO_DO_CODIGO,
    )?;
    let mut lido: NoDisco = serde_json::from_slice(&dados).ok()?;
    lido.nome = nome_limpo(&lido.nome);
    Some(lido)
}

/// Nome de tema para a tela: sem controles e curto.
pub fn nome_limpo(nome: &str) -> String {
    nome.chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Os temas da pessoa: o identificador (`meu:3`) e o nome.
pub fn salvos() -> Vec<(String, String)> {
    let Some(arquivos) = pasta("temas").and_then(|p| std::fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    let mut numeros: Vec<u32> = arquivos
        .flatten()
        .filter_map(|a| a.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
        .take(MAXIMO_DE_ARQUIVOS)
        .collect();
    numeros.sort_unstable();
    numeros
        .into_iter()
        .filter_map(|n| Some((format!("{MEU}{n}"), ler_do_disco(n)?.nome)))
        .collect()
}

/// Abre um tema pelo identificador; `None` se ele não existe mais.
pub fn abrir(id: &str) -> Option<Aberto> {
    if let Some(p) = Pronto::de_id(id) {
        return Some(Aberto::pronto(p));
    }
    let n = numero(id)?;
    let lido = ler_do_disco(n)?;
    let imagem = pasta("temas")
        .and_then(|p| ler_com_limite(&p.join(format!("{n}.png")), 2 * MAXIMO_DA_IMAGEM))
        .and_then(ler_imagem)
        .map(|i| Rc::new(Imagem::nova(i)));
    Some(Aberto {
        tema: ler_codigos(&lido.estilo, &lido.botoes),
        imagem,
    })
}

/// Monta um tema a partir dos códigos, deixando de fora o que não passar.
fn ler_codigos(estilo: &str, botoes: &str) -> Tema {
    Tema {
        estilo: Pronto::Escuro.folha().ler_por_cima(estilo).0,
        botoes: Botoes::ler(botoes).0,
    }
}

/// Salva um tema. Com `id` de um tema da pessoa, grava por cima; senão, cria outro. Devolve o
/// identificador.
pub fn salvar(id: Option<&str>, nome: &str, aberto: &Aberto) -> Option<String> {
    let pasta = pasta("temas")?;
    std::fs::create_dir_all(&pasta).ok()?;
    let n = id.and_then(numero).unwrap_or_else(|| {
        (1..)
            .find(|n| !pasta.join(format!("{n}.json")).exists())
            .unwrap_or(1)
    });
    let texto = serde_json::to_string_pretty(&NoDisco {
        nome: nome_limpo(nome),
        estilo: aberto.tema.estilo.escrever(),
        botoes: aberto.tema.botoes.escrever(),
    })
    .ok()?;
    let imagem = pasta.join(format!("{n}.png"));
    match &aberto.imagem {
        Some(i) => {
            let mut dados = Vec::new();
            i.original()
                .write_to(&mut Cursor::new(&mut dados), ImageFormat::Png)
                .ok()?;
            crate::chave::gravar(&imagem, &dados, true).ok()?;
        }
        None => {
            let _ = std::fs::remove_file(imagem);
        }
    }
    crate::chave::gravar(&pasta.join(format!("{n}.json")), texto.as_bytes(), true).ok()?;
    Some(format!("{MEU}{n}"))
}

pub fn apagar(id: &str) {
    if let (Some(n), Some(pasta)) = (numero(id), pasta("temas")) {
        let _ = std::fs::remove_file(pasta.join(format!("{n}.json")));
        let _ = std::fs::remove_file(pasta.join(format!("{n}.png")));
    }
}

/// Abre uma imagem PNG ou JPEG da pessoa, com limites de tamanho e memória, e reduz as grandes.
pub fn ler_imagem(dados: Vec<u8>) -> Option<RgbaImage> {
    let mut leitor = ImageReader::new(Cursor::new(dados))
        .with_guessed_format()
        .ok()?;
    if !matches!(leitor.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let mut limites = Limits::default();
    limites.max_image_width = Some(12_000);
    limites.max_image_height = Some(12_000);
    limites.max_alloc = Some(400 * 1024 * 1024);
    leitor.limits(limites);
    let imagem = leitor.decode().ok()?;
    Some(
        if imagem.width().max(imagem.height()) > LADO_DA_IMAGEM {
            imagem.thumbnail(LADO_DA_IMAGEM, LADO_DA_IMAGEM)
        } else {
            imagem
        }
        .into_rgba8(),
    )
}

/// As fontes que a pessoa trouxe: o nome da família e o arquivo.
pub fn fontes() -> Vec<(String, Vec<u8>)> {
    let Some(arquivos) = pasta("fontes").and_then(|p| std::fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    arquivos
        .flatten()
        .take(MAXIMO_DE_ARQUIVOS)
        .filter_map(|a| {
            let nome = a.file_name().to_str()?.strip_suffix(".ttf")?.to_string();
            let dados = ler_com_limite(&a.path(), visual::MAXIMO_DA_FONTE)?;
            Some((nome, dados))
        })
        .collect()
}

/// Confere e guarda uma fonte. Devolve o nome da família, que é o do arquivo sem o que a
/// linguagem de estilo não aceita.
pub fn guardar_fonte(arquivo: &str, dados: &[u8]) -> Option<String> {
    if !visual::conferir(dados) {
        return None;
    }
    let nome: String = arquivo
        .rsplit_once('.')
        .map_or(arquivo, |(n, _)| n)
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .take(40)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if nome.is_empty() || stream_tema::familias().contains(&nome.as_str()) {
        return None;
    }
    let pasta = pasta("fontes")?;
    std::fs::create_dir_all(&pasta).ok()?;
    crate::chave::gravar(&pasta.join(format!("{nome}.ttf")), dados, true).ok()?;
    Some(nome)
}

/// Escreve um tema num texto só, para mandar a alguém. A imagem e a fonte não vão junto.
pub fn exportar(nome: &str, tema: &Tema) -> String {
    serde_json::to_string_pretty(&NoDisco {
        nome: nome_limpo(nome),
        estilo: tema.estilo.escrever(),
        botoes: tema.botoes.escrever(),
    })
    .unwrap_or_default()
}

/// Lê um tema recebido de alguém: o nome e o que passou na conferência.
pub fn importar(dados: &[u8]) -> Option<(String, Aberto)> {
    let lido: NoDisco = serde_json::from_slice(dados).ok()?;
    let nome = nome_limpo(&lido.nome);
    Some((
        nome,
        Aberto {
            tema: ler_codigos(&lido.estilo, &lido.botoes),
            imagem: None,
        },
    ))
}

/// A folha de um tema pronto, para "voltar ao padrão".
pub fn folha_padrao() -> Folha {
    Pronto::Escuro.folha()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn so_numeros_viram_caminho() {
        assert_eq!(numero("meu:12"), Some(12));
        for ruim in ["meu:../x", "meu:", "escuro", "meu:1/2", "meu:-1"] {
            assert_eq!(numero(ruim), None, "{ruim}");
        }
    }

    #[test]
    fn tema_vai_e_volta_pelo_arquivo() {
        let tema = Tema {
            estilo: Pronto::Neon.folha(),
            botoes: Botoes::ler("change organize { hidden: yes; }").0,
        };
        let (nome, volta) = importar(exportar("Meu\u{7} tema", &tema).as_bytes()).unwrap();
        assert_eq!(nome, "Meu tema");
        assert_eq!(volta.tema, tema);
        assert!(importar(b"{}").is_none());
    }

    #[test]
    fn imagem_estranha_nao_abre_e_a_grande_encolhe() {
        assert!(ler_imagem(b"<svg/>".to_vec()).is_none());
        let grande = RgbaImage::new(4000, 100);
        let mut dados = Vec::new();
        grande
            .write_to(&mut Cursor::new(&mut dados), ImageFormat::Png)
            .unwrap();
        assert_eq!(ler_imagem(dados).unwrap().width(), LADO_DA_IMAGEM);
    }
}
