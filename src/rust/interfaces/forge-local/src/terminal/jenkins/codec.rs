//! Jenkins command decode and text presentation.
use crate::terminal::parser::safe_text;
use crate::{jenkins::JenkinsCommand, Command, CommandKind};
use forge_ci_common::Response;
use std::ffi::OsString;

pub(crate) fn is_jenkins(kind: CommandKind) -> bool {
    matches!(
        kind,
        CommandKind::JenkinsStatus
            | CommandKind::JenkinsJobs
            | CommandKind::JenkinsQueueList
            | CommandKind::JenkinsRecentBuilds
            | CommandKind::JenkinsBuildPage
            | CommandKind::JenkinsStopBuild
            | CommandKind::JenkinsBuild
            | CommandKind::JenkinsQueue
            | CommandKind::JenkinsBuildStatus
            | CommandKind::JenkinsCancel
    )
}
fn positive(text: &str) -> Result<u64, String> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Jenkins ID must be a positive decimal u64".into());
    }
    let value = text.parse::<u64>().map_err(|_| "Jenkins ID exceeds u64")?;
    if value == 0 {
        return Err("Jenkins ID must be positive".into());
    }
    Ok(value)
}
pub(crate) fn decode(kind: CommandKind, args: &[OsString]) -> Result<Command, String> {
    let words: Vec<_> = args
        .iter()
        .map(|arg| arg.to_str().ok_or("Jenkins arguments must be UTF-8"))
        .collect::<Result<_, _>>()?;
    let command = match kind {
        CommandKind::JenkinsStatus | CommandKind::JenkinsJobs | CommandKind::JenkinsQueueList => {
            if !words.is_empty() {
                return Err("this Jenkins command takes no arguments".into());
            }
            match kind {
                CommandKind::JenkinsStatus => JenkinsCommand::Status,
                CommandKind::JenkinsJobs => JenkinsCommand::Jobs,
                _ => JenkinsCommand::QueueList,
            }
        }
        CommandKind::JenkinsBuild => {
            let Some(job) = words.first() else {
                return Err("jenkins.build needs JOB [NAME=VALUE ...]".into());
            };
            if job.starts_with('-') {
                return Err("job must not look like an option".into());
            }
            let mut parameters = std::collections::BTreeMap::new();
            for parameter in &words[1..] {
                let (name, value) = parameter
                    .split_once('=')
                    .ok_or("build parameters must use NAME=VALUE")?;
                if name.is_empty()
                    || name.starts_with('-')
                    || parameters
                        .insert(name.to_owned(), value.to_owned())
                        .is_some()
                {
                    return Err("build parameter names must be nonempty and unique".into());
                }
            }
            JenkinsCommand::Build {
                job: (*job).to_owned(),
                parameters,
            }
        }
        CommandKind::JenkinsQueue | CommandKind::JenkinsCancel => {
            if words.len() != 1 {
                return Err("this Jenkins command needs exactly one queue ID".into());
            }
            let id = positive(words[0])?;
            if kind == CommandKind::JenkinsQueue {
                JenkinsCommand::Queue { id }
            } else {
                JenkinsCommand::Cancel { id }
            }
        }
        CommandKind::JenkinsRecentBuilds => {
            if !(1..=2).contains(&words.len()) || words[0].starts_with('-') {
                return Err("jenkins.recent-builds needs JOB [LIMIT]".into());
            }
            let limit = if words.len() == 2 {
                positive(words[1])?
            } else {
                50
            };
            if limit > 50 {
                return Err("recent build limit must be between 1 and 50".into());
            }
            JenkinsCommand::RecentBuilds {
                job: words[0].to_owned(),
                limit: limit as u8,
            }
        }
        CommandKind::JenkinsBuildPage => {
            if !(2..=3).contains(&words.len()) || words[0].starts_with('-') {
                return Err("jenkins.build-page needs JOB OFFSET [LIMIT]".into());
            }
            if words[1].is_empty() || !words[1].bytes().all(|b| b.is_ascii_digit()) {
                return Err("build offset must be a nonnegative decimal integer".into());
            }
            let offset = words[1]
                .parse::<u32>()
                .map_err(|_| "build offset exceeds u32")?;
            let limit = if words.len() == 3 {
                positive(words[2])?
            } else {
                50
            };
            if offset > forge_ci_common::MAX_BUILD_PAGE_OFFSET || !(1..=50).contains(&limit) {
                return Err("build offset must be 0 through 100000 and limit 1 through 50".into());
            }
            JenkinsCommand::BuildPage {
                job: words[0].to_owned(),
                offset,
                limit: limit as u8,
            }
        }
        CommandKind::JenkinsBuildStatus | CommandKind::JenkinsStopBuild => {
            if words.len() != 2 || words[0].starts_with('-') {
                return Err("this Jenkins command needs JOB NUMBER".into());
            }
            let job = words[0].to_owned();
            let number = positive(words[1])?;
            if kind == CommandKind::JenkinsStopBuild {
                JenkinsCommand::StopBuild { job, number }
            } else {
                JenkinsCommand::BuildStatus { job, number }
            }
        }
        _ => return Err("not a Jenkins operation".into()),
    };
    command
        .clone()
        .prepared()
        .map_err(|_| "invalid Jenkins arguments")?;
    Ok(Command::Jenkins(command))
}

pub(crate) fn format_output(value: Response) -> String {
    match value {
        Response::Controller(info) => format!(
            "controller=responding\nversion={}\nsecurity={}\ncontroller_executors={}\n",
            info.version
                .as_deref()
                .map(safe_text)
                .unwrap_or_else(|| "not_reported".into()),
            info.use_security,
            info.num_executors
        ),
        Response::Jobs(jobs) => {
            let mut result = format!("count={}\n", jobs.len());
            for job in jobs {
                result.push_str(&format!(
                    "job={}\nstate={}\n",
                    safe_text(&job.name),
                    job.color
                        .as_deref()
                        .map(safe_text)
                        .unwrap_or_else(|| "not_reported".into())
                ));
            }
            result
        }
        Response::Queued(receipt) => format!(
            "acceptance=queued\nqueue_id={}\ncompletion=not_observed\n",
            receipt.id
        ),
        Response::Queue(item) => format!(
            "queue_id={}\ncancelled={}\nblocked={}\nbuildable={}\nwhy={}\nbuild_number={}\n",
            item.id,
            flag(item.cancelled),
            flag(item.blocked),
            flag(item.buildable),
            item.why
                .as_deref()
                .map(safe_text)
                .unwrap_or_else(|| "not_reported".into()),
            item.executable
                .map(|value| value.number.to_string())
                .unwrap_or_else(|| "not_assigned".into())
        ),
        Response::Build(build) => format!(
            "build_number={}\nbuilding={}\nresult={}\nduration_ms={}\nqueue_id={}\n",
            build.number,
            build.building,
            build
                .result
                .as_deref()
                .map(safe_text)
                .unwrap_or_else(|| "not_reported".into()),
            build.duration_ms,
            build
                .queue_id
                .filter(|value| *value > 0)
                .map(|value| value.to_string())
                .unwrap_or_else(|| "not_reported".into())
        ),
        Response::CancelRequested => "cancellation=requested_not_confirmed\n".into(),
        Response::StopRequested => "stop=requested_not_confirmed\n".into(),
        Response::QueueList(list) => format!(
            "{}\n",
            serde_json::to_string(&list).expect("string-only JSON projection")
        ),
        Response::RecentBuilds(list) => format!(
            "{}\n",
            serde_json::to_string(&list).expect("string-only JSON projection")
        ),
        Response::BuildPage(list) => format!(
            "{}\n",
            serde_json::to_string(&list).expect("string-only JSON projection")
        ),
    }
}

fn flag(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "true",
        Some(false) => "false",
        None => "not_reported",
    }
}
