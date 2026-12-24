//! 코딩 에이전트용 MCP 서버. 기록을 읽기만 하고 아무것도 끄거나 바꾸지 않는다.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router, transport::stdio};
use serde::Deserialize;

use crate::ask;

#[derive(Clone)]
struct Moonlet;

#[derive(Deserialize, schemars::JsonSchema)]
struct Hours {
    #[schemars(description = "지금부터 몇 시간 전까지 볼지. 기본 12")]
    hours: Option<f64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct At {
    #[schemars(description = "볼 시각. `14:20`이나 `2026-12-24 14:20`. 이 PC의 시간대")]
    time: String,
    #[schemars(description = "그 시각을 가운데에 두고 몇 분을 볼지. 기본 5")]
    minutes: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Port {
    #[schemars(description = "포트 번호. 예: 5173")]
    port: u16,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Name {
    #[schemars(
        description = "찾을 이름의 일부. 띄어 쓴 낱말이 모두 들어간 것을 찾는다. 예: `타입 검사`, `web Vite`, `eventhubs`"
    )]
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct History {
    #[schemars(description = "이름의 일부나 전체 이름")]
    name: String,
    #[schemars(description = "지금부터 몇 시간 전까지 볼지. 기본 6, 최대 336")]
    hours: Option<f64>,
}

type Answer = Result<String, String>;

fn answer(r: anyhow::Result<String>) -> Answer {
    r.map_err(|e| format!("{e:#}"))
}

#[tool_router]
impl Moonlet {
    #[tool(
        description = "이 PC의 지금 CPU와 메모리, 남은 여유, 평소와 다른 것, 많이 쓰는 것, 열린 포트, 드라이브에 남은 공간, 오래 일하지 않은 개발 서버를 worktree와 컨테이너별로 본다. 무거운 작업이나 개발 서버를 시작하기 전에 먼저 부른다.",
        annotations(read_only_hint = true)
    )]
    fn now(&self) -> Answer {
        answer(ask::now())
    }

    #[tool(
        description = "어떤 포트를 무엇이 열고 있는지 본다. 개발 서버의 포트가 이미 쓰이고 있을 때 어느 worktree나 컨테이너의 것인지, 언제부터 켜져 있었는지 알 수 있다.",
        annotations(read_only_hint = true)
    )]
    fn who_uses_port(&self, Parameters(p): Parameters<Port>) -> Answer {
        answer(ask::port(p.port))
    }

    #[tool(
        description = "최근에 평소와 달랐던 일을 본다. CPU나 메모리가 평소보다 높았던 작업, 계속 늘기만 한 메모리, 컨테이너의 통신 급증과 재시작, 바로 꺼지고 다시 켜지기를 반복하는 프로그램, 기록이 없는 시간이 나온다.",
        annotations(read_only_hint = true)
    )]
    fn what_happened(&self, Parameters(p): Parameters<Hours>) -> Answer {
        answer(ask::events(p.hours.unwrap_or(12.0)))
    }

    #[tool(
        description = "지난 어느 시각에 무엇이 바빴는지 본다. 오류나 지연이 난 시각을 앱 로그에서 찾은 뒤, 그때 어떤 작업과 컨테이너가 바빴는지 맞춰 볼 때 쓴다.",
        annotations(read_only_hint = true)
    )]
    fn at_time(&self, Parameters(p): Parameters<At>) -> Answer {
        answer(ask::at(&p.time, p.minutes.unwrap_or(5)))
    }

    #[tool(
        description = "어떤 작업이 보통 CPU와 메모리를 얼마나 쓰고 얼마나 걸리는지 지난 기록에서 본다. 지금 시작해도 되는지, 나중으로 미룰지 정할 때 쓴다.",
        annotations(read_only_hint = true)
    )]
    fn usual_cost(&self, Parameters(p): Parameters<Name>) -> Answer {
        answer(ask::task(&p.name))
    }

    #[tool(
        description = "작업이나 컨테이너 하나의 CPU, 메모리, GPU, 디스크, 네트워크가 시간에 따라 어떻게 변했는지 표로 본다.",
        annotations(read_only_hint = true)
    )]
    fn history(&self, Parameters(p): Parameters<History>) -> Answer {
        answer(ask::history(&p.name, p.hours.unwrap_or(6.0)))
    }
}

#[tool_handler]
impl ServerHandler for Moonlet {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("moonlet", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "이 PC의 CPU와 메모리를 worktree, 개발 서버, 도커 컨테이너별로 기록한 것을 조회한다. \
             CPU는 PC 전체를 100%로 본 값이고, 메모리는 작업 관리자의 「메모리」와 같다. \
             읽기 전용이라 프로세스를 끄지 못한다. 여기 나온 것을 끄기 전에는 그것을 띄운 사람이나 세션에 확인한다.",
            )
    }
}

pub fn run() -> anyhow::Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        Moonlet.serve(stdio()).await?.waiting().await?;
        Ok(())
    })
}
