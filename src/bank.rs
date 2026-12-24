//! 은행과 공공기관 사이트가 깔게 하는 보안 프로그램을 알아본다.
//!
//! 실행 파일 이름은 버전마다 바뀌고 무슨 프로그램인지 알기 어려워, 설치 폴더에 들어 있는 회사나 제품
//! 이름으로 찾는다. 지웠다고 생각해도 서비스로 남아 있는 일이 많아 한곳에 모아 보인다.

/// 목록에서 이 이름으로 묶인다.
pub const PLACE: &str = "은행 보안 프로그램";

/// 설치 폴더의 일부(소문자)와 화면에 보일 이름.
const FOLDERS: [(&str, &str); 21] = [
    // 설치된 PC에서 폴더를 확인했다.
    (r"\ipinside", "IPinside"),
    (r"\iniline\crossex", "CrossEX"),
    (r"\softchain\", "EVCSPNx"),
    (r"\vpwalletservice\", "ISP/페이북"),
    (r"\kica\", "한국정보인증"),
    // 공개된 자료나 회사 이름을 따랐다.
    (r"\raonsecure\touchen nxkey", "TouchEn nxKey"),
    (r"\raonsecure\", "RaonSecure"),
    (r"\ahnlab\safe transaction", "AhnLab Safe Transaction"),
    (r"\nprotect", "nProtect"),
    (r"\wizvera\veraport", "Veraport"),
    (r"\wizvera\delfino", "Delfino"),
    (r"\wizvera\", "Wizvera"),
    (r"\initech\", "INISAFE"),
    (r"\magicline", "MagicLine"),
    (r"\dreamsecurity\", "MagicLine"),
    (r"\softforum\", "AnySign"),
    (r"\hancomwith\", "AnySign"),
    (r"\yettiesoft\", "VestCert"),
    (r"\keysharp", "KeySharp"),
    (r"\markany\", "MarkAny"),
    (r"\epagesafer", "e-PageSafer"),
];

/// `path`는 소문자여야 한다.
pub fn product(path: &str) -> Option<&'static str> {
    FOLDERS.iter().find(|(part, _)| path.contains(part)).map(|(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 설치_폴더로_알아본다() {
        let of = |tail: &str| product(&format!(r"\device\harddiskvolume3\program files (x86)\{tail}"));
        assert_eq!(of(r"ipinside_lws\i3gmainsvc.exe"), Some("IPinside"));
        assert_eq!(of(r"iniline\crossex\crossex\obcrossexservice.exe"), Some("CrossEX"));
        assert_eq!(of(r"raonsecure\touchen nxkey\ckagentnxe.exe"), Some("TouchEn nxKey"));
        // 같은 회사의 백신은 은행 때문에 깔린 것이 아니다.
        assert_eq!(of(r"ahnlab\v3lite40\v3lite.exe"), None);
        assert_eq!(of(r"google\chrome\application\chrome.exe"), None);
    }
}
