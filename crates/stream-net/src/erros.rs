//! Erros da conexão, classificados: cada causa tem um código (`REDE-2`), diz de que lado está
//! o problema e se é certeza ou só a causa mais provável. A interface traduz a causa e o que
//! fazer; o `detalhe` é técnico, para o botão "Copiar detalhes", e nunca leva endereço IP.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Por que não conectou ou por que acabou.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Causa {
    ConviteVazio,
    ConviteInvalido,
    /// Convite de 16 letras, das versões antigas do app.
    ConviteAntigo,
    /// Não chegou ao servidor de encontro nem a nenhum relay.
    SemEncontro,
    /// Ninguém respondeu ao convite.
    SemResposta,
    Recusado,
    Cheia,
    /// Nenhum DNS achou os servidores que dizem o endereço público.
    DnsSemStun,
    /// O DNS funcionou, mas o STUN não respondeu: UDP provavelmente bloqueado.
    StunMudo,
    /// A porta pública muda a cada destino.
    NatSimetrico,
    /// Foi aceito, mas a resposta do outro PC não chegou.
    RespostaPerdida,
    /// Não deu para abrir o caminho direto e nada explica.
    SemCaminho,
    /// Abriu e depois caiu.
    Caiu,
    TransmissaoTerminou,
    VoceSaiu,
    PessoaSaiu,
    Removido,
    Interno,
}

impl Causa {
    pub const TODAS: [Causa; 18] = [
        Causa::ConviteVazio,
        Causa::ConviteInvalido,
        Causa::ConviteAntigo,
        Causa::SemEncontro,
        Causa::SemResposta,
        Causa::Recusado,
        Causa::Cheia,
        Causa::DnsSemStun,
        Causa::StunMudo,
        Causa::NatSimetrico,
        Causa::RespostaPerdida,
        Causa::SemCaminho,
        Causa::Caiu,
        Causa::TransmissaoTerminou,
        Causa::VoceSaiu,
        Causa::PessoaSaiu,
        Causa::Removido,
        Causa::Interno,
    ];

    /// Código curto, igual em todos os idiomas.
    pub const fn codigo(self) -> &'static str {
        match self {
            Causa::ConviteVazio | Causa::ConviteInvalido | Causa::ConviteAntigo => "CONVITE-1",
            Causa::SemEncontro => "ENCONTRO-1",
            Causa::SemResposta => "ENCONTRO-2",
            Causa::Recusado => "ENTRADA-1",
            Causa::Cheia => "ENTRADA-2",
            Causa::DnsSemStun => "REDE-1",
            Causa::StunMudo => "REDE-2",
            Causa::NatSimetrico => "REDE-3",
            Causa::RespostaPerdida => "REDE-4",
            Causa::SemCaminho => "REDE-5",
            Causa::Caiu => "REDE-6",
            Causa::TransmissaoTerminou | Causa::VoceSaiu | Causa::PessoaSaiu | Causa::Removido => {
                "FIM-1"
            }
            Causa::Interno => "APP-1",
        }
    }

    /// Fim normal, não uma falha.
    pub const fn e_fim_normal(self) -> bool {
        matches!(
            self,
            Causa::TransmissaoTerminou | Causa::VoceSaiu | Causa::PessoaSaiu | Causa::Removido
        )
    }

    /// Texto em português, para registros e para o `Display` (a interface usa a tradução dela).
    pub const fn texto(self) -> &'static str {
        match self {
            Causa::ConviteVazio => "cole o convite de quem está transmitindo",
            Causa::ConviteInvalido => "este convite não é válido",
            Causa::ConviteAntigo => "este convite é de uma versão antiga do Stream",
            Causa::SemEncontro => "não deu para chegar ao meio de encontro",
            Causa::SemResposta => "ninguém respondeu ao convite",
            Causa::Recusado => "quem transmite recusou o pedido",
            Causa::Cheia => "a transmissão já está cheia",
            Causa::DnsSemStun => "o DNS não achou os servidores que descobrem o endereço público",
            Causa::StunMudo => "a rede parece bloquear o UDP",
            Causa::NatSimetrico => "o roteador troca de porta a cada conexão (NAT simétrico)",
            Causa::RespostaPerdida => "a resposta do outro PC não chegou",
            Causa::SemCaminho => "não deu para abrir a conexão direta entre os dois PCs",
            Causa::Caiu => "a conexão caiu",
            Causa::TransmissaoTerminou => "a transmissão terminou",
            Causa::VoceSaiu => "você saiu",
            Causa::PessoaSaiu => "a pessoa saiu",
            Causa::Removido => "quem transmite removeu você",
            Causa::Interno => "erro interno",
        }
    }
}

/// De que lado está o problema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lado {
    Este,
    Outro,
    Ambos,
    #[default]
    Desconhecido,
}

/// Erro de rede classificado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroRede {
    pub causa: Causa,
    pub lado: Lado,
    /// A causa não é certa, só a mais provável.
    pub provavel: bool,
    /// Texto técnico, sem IP. Pode ser vazio.
    pub detalhe: String,
}

impl ErroRede {
    pub fn interno(detalhe: impl Into<String>) -> Self {
        Self::nova(Causa::Interno, detalhe)
    }

    pub fn nova(causa: Causa, detalhe: impl Into<String>) -> Self {
        Self {
            causa,
            lado: Lado::Desconhecido,
            provavel: false,
            detalhe: sem_enderecos(&detalhe.into()),
        }
    }

    pub const fn codigo(&self) -> &'static str {
        self.causa.codigo()
    }
}

impl From<Causa> for ErroRede {
    fn from(causa: Causa) -> Self {
        Self::nova(causa, "")
    }
}

impl fmt::Display for ErroRede {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.causa.texto(), self.codigo())?;
        if !self.detalhe.is_empty() {
            write!(f, ": {}", self.detalhe)?;
        }
        Ok(())
    }
}

impl std::error::Error for ErroRede {}

impl From<std::io::Error> for ErroRede {
    fn from(e: std::io::Error) -> Self {
        ErroRede::interno(e.to_string())
    }
}

/// Troca endereços IP por `[ip]`: o detalhe é feito para a pessoa copiar e mandar a alguém.
pub fn sem_enderecos(texto: &str) -> String {
    let do_ip = |c: char| c.is_ascii_hexdigit() || matches!(c, '.' | ':');
    let mut saida = String::with_capacity(texto.len());
    let mut palavra = String::new();
    let fechar = |palavra: &mut String, saida: &mut String| {
        // Tira a pontuação das pontas ("10.0.0.1:80." no fim de uma frase).
        let miolo = palavra.trim_matches(|c| c == '.' || c == ':');
        // "10.0.0.1:80" separado pelo último ":".
        let sem_porta = miolo.rsplit_once(':').map_or(miolo, |(ip, _)| ip);
        let e_ip = |t: &str| t.parse::<std::net::IpAddr>().is_ok();
        if !miolo.is_empty() && (e_ip(miolo) || e_ip(sem_porta)) {
            saida.push_str(&palavra.replacen(miolo, "[ip]", 1));
        } else {
            saida.push_str(palavra);
        }
        palavra.clear();
    };
    for c in texto.chars() {
        if do_ip(c) {
            palavra.push(c);
        } else {
            fechar(&mut palavra, &mut saida);
            saida.push(c);
        }
    }
    fechar(&mut palavra, &mut saida);
    saida
}

/// O que este PC descobriu sobre a própria rede ao preparar a conexão. Vai para a outra ponta
/// (cifrado, sem endereços) para os dois saberem de que lado está o problema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Diagnostico {
    /// O STUN estava ligado nas configurações.
    pub usou_stun: bool,
    /// Algum DNS (o do sistema ou o de reserva) achou os servidores.
    pub dns: bool,
    /// O DNS do sistema falhou e a reserva resolveu.
    pub dns_reserva: bool,
    /// Algum servidor STUN respondeu.
    pub stun: bool,
    /// A porta pública mudou de um servidor para outro.
    pub nat_simetrico: bool,
    /// O roteador abriu uma porta (UPnP, NAT-PMP ou PCP).
    pub porta_aberta: bool,
    pub ipv6: bool,
}

impl Diagnostico {
    /// Uma linha para os detalhes copiados.
    pub fn resumo(&self) -> String {
        let sn = |v: bool| if v { "sim" } else { "não" };
        format!(
            "stun ligado: {}, dns: {}, dns reserva: {}, stun respondeu: {}, nat simétrico: {}, \
             porta aberta: {}, ipv6: {}",
            sn(self.usou_stun),
            sn(self.dns),
            sn(self.dns_reserva),
            sn(self.stun),
            sn(self.nat_simetrico),
            sn(self.porta_aberta),
            sn(self.ipv6)
        )
    }
}

/// Explica por que a conexão direta não abriu, juntando o que os dois lados viram.
/// `recebeu` diz se chegou algum pacote da outra ponta.
pub fn classificar(este: &Diagnostico, outro: Option<&Diagnostico>, recebeu: bool) -> ErroRede {
    let lado = |teste: fn(&Diagnostico) -> bool| match (teste(este), outro.is_some_and(teste)) {
        (true, true) => Some(Lado::Ambos),
        (true, false) => Some(Lado::Este),
        (false, true) => Some(Lado::Outro),
        (false, false) => None,
    };
    type Regra = (Causa, fn(&Diagnostico) -> bool);
    let regras: [Regra; 3] = [
        (Causa::DnsSemStun, |d| d.usou_stun && !d.dns),
        (Causa::StunMudo, |d| d.usou_stun && d.dns && !d.stun),
        (Causa::NatSimetrico, |d| d.nat_simetrico),
    ];
    let achada = regras
        .into_iter()
        .find_map(|(causa, teste)| Some((causa, lado(teste)?)));
    let (causa, lado) = achada.unwrap_or((Causa::SemCaminho, Lado::Desconhecido));
    let mut detalhe = format!("este PC: {}", este.resumo());
    match outro {
        Some(o) => detalhe.push_str(&format!("; outro PC: {}", o.resumo())),
        None => detalhe.push_str("; outro PC: sem informação"),
    }
    detalhe.push_str(if recebeu {
        "; chegou pacote do outro PC"
    } else {
        "; nenhum pacote do outro PC"
    });
    ErroRede {
        causa,
        lado,
        provavel: true,
        detalhe,
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    const BOA: Diagnostico = Diagnostico {
        usou_stun: true,
        dns: true,
        dns_reserva: false,
        stun: true,
        nat_simetrico: false,
        porta_aberta: false,
        ipv6: false,
    };

    #[test]
    fn classifica_pela_causa_mais_basica() {
        let sem_dns = Diagnostico {
            dns: false,
            stun: false,
            ..BOA
        };
        let mudo = Diagnostico { stun: false, ..BOA };
        let simetrico = Diagnostico {
            nat_simetrico: true,
            ..BOA
        };
        let e = classificar(&sem_dns, Some(&simetrico), false);
        assert_eq!((e.causa, e.lado), (Causa::DnsSemStun, Lado::Este));
        let e = classificar(&BOA, Some(&mudo), false);
        assert_eq!((e.causa, e.lado), (Causa::StunMudo, Lado::Outro));
        let e = classificar(&simetrico, Some(&simetrico), false);
        assert_eq!((e.codigo(), e.lado), ("REDE-3", Lado::Ambos));
        let e = classificar(&BOA, None, true);
        assert_eq!((e.codigo(), e.lado), ("REDE-5", Lado::Desconhecido));
        assert!(e.provavel);
    }

    #[test]
    fn detalhe_nunca_leva_ip() {
        for (texto, esperado) in [
            ("falhou em 192.168.0.10:47900.", "falhou em [ip]."),
            ("de [2001:db8::1]:80 fim", "de [[ip]]:80 fim"),
            ("10.0.0.1", "[ip]"),
            ("versão 1.2 às 10:30", "versão 1.2 às 10:30"),
        ] {
            assert_eq!(ErroRede::interno(texto).detalhe, esperado);
        }
    }

    #[test]
    fn toda_causa_tem_codigo_e_texto() {
        for causa in Causa::TODAS {
            assert!(causa.codigo().contains('-'));
            assert!(!causa.texto().is_empty());
        }
    }
}
