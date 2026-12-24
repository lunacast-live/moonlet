use moonlet::{ask, group, mcp, record, sample, store};

const HELP: &str = "\
moonlet record            화면 없이 계속 기록한다
moonlet mcp               코딩 에이전트가 조회하는 MCP 서버(stdio)
moonlet now               지금 상태
moonlet port <번호>       그 포트를 연 것
moonlet events [시간]     최근에 평소와 달랐던 일(기본 12시간)
moonlet at <시각> [분]    그 시각에 바빴던 것. 예: moonlet at 14:20
moonlet task <이름>       그 작업이 보통 쓰는 양
moonlet history <이름> [시간]
moonlet peek              기록 없이 한 번만 재기";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let number = |i: usize, default: f64| arg(i).map_or(Ok(default), str::parse);
    let text = match arg(0) {
        Some("record") => return record::run(),
        Some("mcp") => return mcp::run(),
        Some("peek") => return peek(),
        Some("now") => ask::now()?,
        Some("port") => ask::port(arg(1).unwrap_or_default().parse()?)?,
        Some("events") => ask::events(number(1, 12.0)?)?,
        Some("at") => ask::at(arg(1).unwrap_or_default(), number(2, 5.0)? as i64)?,
        Some("task") => ask::task(&args[1..].join(" "))?,
        Some("history") => ask::history(arg(1).unwrap_or_default(), number(2, 6.0)?)?,
        _ => HELP.to_owned(),
    };
    println!("{text}");
    Ok(())
}

/// 한 번만 재서 보여 준다. 기록하지 않는다.
fn peek() -> anyhow::Result<()> {
    let mut sampler = sample::Sampler::new();
    sampler.sample()?;
    std::thread::sleep(std::time::Duration::from_secs(2));
    let Some(s) = sampler.sample()? else { anyhow::bail!("표본이 없습니다") };
    let mut groups = group::Grouper::default().group(&s.procs)?;
    let sum: f64 = s.procs.iter().map(|p| p.cpu).sum();
    println!(
        "CPU {:.1}%(프로세스 합 {sum:.1}%), 메모리 {:.1}/{:.1}GB, 프로세스 {}개",
        s.totals.cpu,
        store::mb(s.totals.mem_used) / 1024.0,
        store::mb(s.totals.mem_total) / 1024.0,
        s.procs.len()
    );
    groups.sort_by_key(|g| std::cmp::Reverse(g.mem));
    for g in groups {
        println!("{:>5.1}% {:>7.0}MB {:>3}개 {}", g.cpu, store::mb(g.mem), g.procs, g.key.title());
    }
    Ok(())
}
