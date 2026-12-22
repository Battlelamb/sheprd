//! Moving the caller's workspace into one of the sidebar's groups, which the
//! local desktop keeps (`sidebar::hosted::project_groups`).
use crate::{
    control::protocol::{ErrorCode, Response},
    endpoint::Endpoint,
    sidebar::hosted::project_groups::{Groups, hue_for},
};
use gpui::App;

pub(super) fn place(
    endpoint: &Endpoint,
    workspace: &sheprd_session::Workspace,
    group: Option<String>,
    cx: &mut App,
) -> Response {
    let placeable =
        crate::sidebar::hosted::groups_for(endpoint, cx).map(|groups| groups.placeable(workspace));
    match placeable {
        None => {
            return Response::error(
                ErrorCode::Unsupported,
                "Groups hold this computer's checkouts only",
            );
        }
        Some(false) => {
            return Response::error(
                ErrorCode::InvalidRequest,
                "This workspace cannot join a group",
            );
        }
        Some(true) => {}
    }
    let groups = cx.global_mut::<Groups>();
    let Some(name) = group else {
        groups.place(workspace, None);
        return Response::done(format!("Took {} out of its group", workspace.label));
    };
    let id = match groups.named(&name) {
        Some(id) => id,
        None => match groups.create_with(&name, None, Some(hue_for(&name))) {
            Ok(id) => id,
            Err(error) => return Response::error(ErrorCode::InvalidRequest, error.to_string()),
        },
    };
    groups.place(workspace, Some(id));
    let name = groups.get(id).map_or(name, |group| group.name.clone());
    Response::done(format!("Moved {} to {name}", workspace.label))
}
