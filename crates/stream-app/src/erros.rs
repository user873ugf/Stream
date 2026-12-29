//! Os erros da conexão explicados: o que houve, de que lado, o que fazer e os detalhes para
//! copiar. A classificação vem do `stream-net`; aqui só há texto e desenho.

use eframe::egui::{self, vec2};
use stream_net::{Causa, ErroRede, Lado};

use crate::textos::{T, t, tf};
use crate::visual::atual;
use crate::visual::componentes::{self as c, Botao, Cara};
use crate::visual::icones::Icone;

/// Quem está lendo o erro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leitor {
    Transmite,
    Assiste,
}

const fn o_que_houve(causa: Causa) -> T {
    match causa {
        Causa::ConviteVazio => T::ErroConviteVazio,
        Causa::ConviteInvalido => T::ErroConviteInvalido,
        Causa::ConviteAntigo => T::ErroConviteAntigo,
        Causa::SemEncontro => T::ErroSemEncontro,
        Causa::SemResposta => T::ErroSemResposta,
        Causa::Recusado => T::ErroRecusado,
        Causa::Cheia => T::ErroCheia,
        Causa::DnsSemStun => T::ErroDns,
        Causa::StunMudo => T::ErroUdp,
        Causa::NatSimetrico => T::ErroNat,
        Causa::RespostaPerdida => T::ErroResposta,
        Causa::SemCaminho => T::ErroSemCaminho,
        Causa::Caiu => T::ErroCaiu,
        Causa::TransmissaoTerminou => T::FimTerminou,
        Causa::VoceSaiu => T::FimVoceSaiu,
        Causa::PessoaSaiu => T::FimPessoaSaiu,
        Causa::Removido => T::FimRemovido,
        Causa::Interno => T::ErroInterno,
    }
}

const fn o_que_fazer(causa: Causa) -> Option<T> {
    Some(match causa {
        Causa::ConviteVazio | Causa::ConviteInvalido => T::FazerConvite,
        Causa::ConviteAntigo => T::FazerConviteAntigo,
        Causa::SemEncontro => T::FazerEncontro,
        Causa::SemResposta => T::FazerSemResposta,
        Causa::Recusado => T::FazerRecusado,
        Causa::Cheia => T::FazerCheia,
        Causa::DnsSemStun => T::FazerDns,
        Causa::StunMudo => T::FazerUdp,
        Causa::NatSimetrico => T::FazerNat,
        Causa::RespostaPerdida | Causa::Caiu => T::FazerDeNovo,
        Causa::SemCaminho | Causa::Interno => T::FazerDetalhes,
        Causa::TransmissaoTerminou | Causa::VoceSaiu | Causa::PessoaSaiu | Causa::Removido => {
            return None;
        }
    })
}

/// De que lado está o problema, na visão de quem lê.
fn lado(erro: &ErroRede) -> Option<T> {
    match erro.lado {
        Lado::Desconhecido => None,
        Lado::Ambos => Some(T::LadoAmbos),
        Lado::Este => Some(T::LadoEste),
        Lado::Outro => Some(T::LadoOutro),
    }
}

pub fn titulo(erro: &ErroRede) -> &'static str {
    t(o_que_houve(erro.causa))
}

/// O texto do botão "Copiar detalhes". O `detalhe` já vem sem endereços.
pub fn detalhes(erro: &ErroRede, leitor: Leitor) -> String {
    let papel = match leitor {
        Leitor::Transmite => "transmite",
        Leitor::Assiste => "assiste",
    };
    format!(
        "Stream {} ({} {}), {papel}\n{} ({:?}, {:?}{})\n{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        erro.codigo(),
        erro.causa,
        erro.lado,
        if erro.provavel { ", provável" } else { "" },
        erro.detalhe,
    )
}

/// Cartão com o erro inteiro. `quem`: a pessoa que não conseguiu entrar (para quem transmite).
/// Devolve `true` se a pessoa dispensou.
pub fn cartao(ui: &mut egui::Ui, erro: &ErroRede, leitor: Leitor, quem: Option<&str>) -> bool {
    let v = atual();
    let normal = erro.causa.e_fim_normal();
    let mut dispensar = false;
    c::cartao(ui, (!normal).then(|| v.alerta()), |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            let (icone, cor) = if normal {
                (Icone::Info, v.apagado())
            } else {
                (Icone::Alerta, v.alerta())
            };
            c::icone(ui, icone, 18.0, cor);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                dispensar = Botao::icone(Icone::Fechar, t(T::Dispensar))
                    .cara(Cara::Leve)
                    .minimo(vec2(28.0, 28.0))
                    .mostrar(ui)
                    .clicked();
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    if let Some(quem) = quem {
                        c::apoio(ui, &tf(T::NaoEntrou, &[("nome", &quem)]));
                    }
                    c::subtitulo(ui, titulo(erro));
                });
            });
        });
        if let Some(lado) = lado(erro) {
            let mut texto = t(lado).to_string();
            if erro.provavel {
                texto = format!("{} {texto}", t(T::CausaProvavel));
            }
            c::apoio(ui, &texto);
        } else if erro.provavel {
            c::apoio(ui, t(T::CausaProvavel));
        }
        if let Some(fazer) = o_que_fazer(erro.causa) {
            c::texto(ui, t(fazer));
        }
        if !normal {
            ui.horizontal(|ui| {
                c::apoio(ui, erro.codigo());
                if Botao::novo(t(T::CopiarDetalhes))
                    .com_icone(Icone::Copiar)
                    .minimo(vec2(0.0, 30.0))
                    .mostrar(ui)
                    .clicked()
                {
                    ui.ctx().copy_text(detalhes(erro, leitor));
                }
            });
        }
    });
    dispensar
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn toda_falha_diz_o_que_fazer_e_o_fim_normal_nao() {
        for causa in Causa::TODAS {
            assert_eq!(o_que_fazer(causa).is_none(), causa.e_fim_normal());
        }
    }

    #[test]
    fn detalhes_nao_levam_endereco() {
        let erro = ErroRede::nova(Causa::SemCaminho, "tentou 203.0.113.7:4000 e 2001:db8::1");
        let texto = detalhes(&erro, Leitor::Assiste);
        assert!(texto.contains("REDE-5") && !texto.contains("203.0") && !texto.contains("db8"));
    }
}
