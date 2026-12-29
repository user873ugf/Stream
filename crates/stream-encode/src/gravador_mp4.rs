//! Gravador de .mp4 em Rust puro (crate `mp4`), usado no macOS. Recebe pacotes H.264 em
//! Annex B e grava cada quadro como uma amostra AVC (tamanho de 4 bytes antes de cada NAL).

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use mp4::{AvcConfig, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig, TrackType};

use crate::{ErroGravacao, Pacote, unidades_nal};

/// Relógio das amostras: 100 ns, o mesmo dos pacotes.
const ESCALA: u32 = 10_000_000;

pub struct GravadorSistema {
    escritor: Option<Mp4Writer<BufWriter<File>>>,
    largura: u16,
    altura: u16,
    duracao: u32,
    /// Tempo do primeiro quadro gravado (os tempos do arquivo contam a partir dele).
    inicio: Option<i64>,
    /// Quadro anterior, gravado quando chega o seguinte (para saber a duração dele).
    pendente: Option<(i64, bool, Vec<u8>)>,
    ultimo: i64,
}

fn erro(e: impl std::fmt::Display) -> ErroGravacao {
    ErroGravacao(format!("não deu para gravar: {e}"))
}

impl GravadorSistema {
    pub fn novo(
        caminho: &Path,
        largura: u32,
        altura: u32,
        quadros_por_segundo: u32,
    ) -> Result<Self, ErroGravacao> {
        let arquivo = File::create(caminho).map_err(erro)?;
        let config = Mp4Config {
            major_brand: str::parse("isom").map_err(erro)?,
            minor_version: 512,
            compatible_brands: vec![
                str::parse("isom").map_err(erro)?,
                str::parse("iso2").map_err(erro)?,
                str::parse("avc1").map_err(erro)?,
                str::parse("mp41").map_err(erro)?,
            ],
            timescale: 1000,
        };
        let escritor = Mp4Writer::write_start(BufWriter::new(arquivo), &config).map_err(erro)?;
        Ok(Self {
            escritor: Some(escritor),
            largura: largura.min(u32::from(u16::MAX)) as u16,
            altura: altura.min(u32::from(u16::MAX)) as u16,
            duracao: ESCALA / quadros_por_segundo.max(1),
            inicio: None,
            pendente: None,
            ultimo: 0,
        })
    }

    pub fn escrever(&mut self, pacote: &Pacote) -> Result<(), ErroGravacao> {
        let Some(escritor) = self.escritor.as_mut() else {
            return Ok(());
        };
        if self.inicio.is_none() {
            // Só começa num quadro-chave, que traz o SPS e o PPS para o cabeçalho do arquivo.
            if !pacote.chave {
                return Ok(());
            }
            let nals = unidades_nal(&pacote.dados);
            let sps = nals.iter().find(|n| n[0] & 0x1F == 7);
            let pps = nals.iter().find(|n| n[0] & 0x1F == 8);
            let (Some(sps), Some(pps)) = (sps, pps) else {
                return Ok(());
            };
            escritor
                .add_track(&TrackConfig {
                    track_type: TrackType::Video,
                    timescale: ESCALA,
                    language: "und".into(),
                    media_conf: MediaConfig::AvcConfig(AvcConfig {
                        width: self.largura,
                        height: self.altura,
                        seq_param_set: sps.to_vec(),
                        pic_param_set: pps.to_vec(),
                    }),
                })
                .map_err(erro)?;
            self.inicio = Some(pacote.tempo_100ns);
        }
        let inicio = self.inicio.unwrap_or(pacote.tempo_100ns);
        let tempo = (pacote.tempo_100ns - inicio).max(self.ultimo);
        self.ultimo = tempo;
        // Cada NAL com o tamanho na frente; SPS, PPS e delimitadores ficam só no cabeçalho.
        let mut amostra = Vec::with_capacity(pacote.dados.len() + 16);
        for nal in unidades_nal(&pacote.dados) {
            if matches!(nal[0] & 0x1F, 7..=9) {
                continue;
            }
            amostra.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            amostra.extend_from_slice(nal);
        }
        if let Some(anterior) = self.pendente.replace((tempo, pacote.chave, amostra)) {
            let duracao = (tempo - anterior.0).clamp(1, i64::from(u32::MAX)) as u32;
            self.gravar(anterior, duracao)?;
        }
        Ok(())
    }

    fn gravar(
        &mut self,
        (tempo, chave, dados): (i64, bool, Vec<u8>),
        duracao: u32,
    ) -> Result<(), ErroGravacao> {
        let Some(escritor) = self.escritor.as_mut() else {
            return Ok(());
        };
        escritor
            .write_sample(
                1,
                &Mp4Sample {
                    start_time: tempo as u64,
                    duration: duracao,
                    rendering_offset: 0,
                    is_sync: chave,
                    bytes: dados.into(),
                },
            )
            .map_err(erro)
    }

    pub fn segundos(&self) -> f64 {
        self.ultimo as f64 / f64::from(ESCALA)
    }

    /// Grava o último quadro e o índice no fim do arquivo (sem isso o .mp4 fica ilegível).
    pub fn finalizar(mut self) -> Result<(), ErroGravacao> {
        if let Some(ultimo) = self.pendente.take() {
            let duracao = self.duracao;
            self.gravar(ultimo, duracao)?;
        }
        if self.inicio.is_none() {
            // Nenhum quadro-chave chegou: não há trilha para fechar.
            self.escritor = None;
            return Ok(());
        }
        if let Some(mut escritor) = self.escritor.take() {
            escritor.write_end().map_err(erro)?;
            use std::io::Write as _;
            escritor.into_writer().flush().map_err(erro)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::CodecDeVideo;

    #[test]
    fn grava_um_mp4_que_pode_ser_lido_de_volta() {
        let pasta = std::env::temp_dir().join(format!("stream-mp4-{}", std::process::id()));
        std::fs::create_dir_all(&pasta).unwrap();
        let caminho = pasta.join("teste.mp4");
        let mut g = GravadorSistema::novo(&caminho, 1280, 720, 60).unwrap();
        // SPS e PPS de um H.264 1280 × 720 (perfil High) e duas fatias falsas.
        let sps = [
            0x67, 0x64, 0x00, 0x1F, 0xAC, 0xD9, 0x40, 0x50, 0x05, 0xBB, 0x01, 0x10,
        ];
        let pps = [0x68, 0xEB, 0xE3, 0xCB, 0x22, 0xC0];
        let mut chave = vec![0, 0, 0, 1];
        chave.extend_from_slice(&sps);
        chave.extend_from_slice(&[0, 0, 0, 1]);
        chave.extend_from_slice(&pps);
        chave.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00]);
        let delta = vec![0, 0, 0, 1, 0x41, 0x9A, 0x02];
        let pacote = |dados: Vec<u8>, tempo: i64, chave: bool| Pacote {
            versao: crate::Versao {
                codec: crate::CodecDeVideo::H264,
                resolucao: crate::Resolucao::P720,
            },
            dados,
            tempo_100ns: tempo,
            chave,
        };
        // Um quadro antes do primeiro quadro-chave é ignorado.
        g.escrever(&pacote(delta.clone(), 0, false)).unwrap();
        g.escrever(&pacote(chave, 1_000_000, true)).unwrap();
        g.escrever(&pacote(delta, 1_166_667, false)).unwrap();
        g.finalizar().unwrap();

        let arquivo = File::open(&caminho).unwrap();
        let tamanho = arquivo.metadata().unwrap().len();
        let leitor =
            mp4::Mp4Reader::read_header(std::io::BufReader::new(arquivo), tamanho).unwrap();
        let trilha = leitor.tracks().get(&1).unwrap();
        assert_eq!(trilha.sample_count(), 2);
        assert_eq!(trilha.width(), 1280);
        assert_eq!(trilha.sequence_parameter_set().unwrap(), &sps);
        let _ = std::fs::remove_dir_all(pasta);
    }
}
