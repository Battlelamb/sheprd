//! Decode a chat task inside the Luau sandbox.
use super::{Site, Step, Text};
use crate::{ChatTask, Watch};

pub(super) fn read(site: Site, table: &mlua::Table) -> mlua::Result<Step> {
    site.only(
        table,
        &[
            "cwd",
            "branch",
            "workspace",
            "harness",
            "chat",
            "watch",
            "prompt",
            "timeout",
            "check",
        ],
    )?;
    let chat = site.optional_text(table, Text::name("chat"))?;
    if chat
        .as_ref()
        .is_some_and(|key| key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(site.refuse(crate::Problem::Range {
            field: "chat",
            range: "a host-issued conversation fingerprint",
        }));
    }
    let watch = site
        .optional_text(table, Text::body("watch", 1024))?
        .map(|text| {
            serde_json::from_str::<Watch>(&text)
                .ok()
                .filter(|w| w.valid() && chat.is_some())
                .ok_or_else(|| {
                    site.refuse(crate::Problem::Range {
                        field: "watch",
                        range: "a single PR with selected events and a fixed chat",
                    })
                })
        })
        .transpose()?;
    Ok(Step::ChatTask {
        task: Box::new(ChatTask {
            cwd: site.required_text(table, Text::body("cwd", 4096))?,
            workspace: site.required_text(table, Text::body("workspace", 4096))?,
            branch: site.required_text(table, Text::body("branch", 1024))?,
            harness: site.required_text(table, Text::name("harness"))?,
            prompt: site.required_text(table, Text::body("prompt", 64 * 1024))?,
            chat,
            watch,
        }),
    })
}
