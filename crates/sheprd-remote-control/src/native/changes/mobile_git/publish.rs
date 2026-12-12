//! GitHub.com publishing is an explicit host opt-in, separate from read-only
//! GitHub CLI access. The preview binds the acting viewer, repository node IDs,
//! exact branch tips, and the local checkout to the subsequent confirmation.
use super::*;
use checkout::{Status, oid};
use serde_json::{Value, json};
use sheprd_github::pull_request::run_bytes;
use sheprd_github::{Repo, Server, ServerToken, github_repo, pull_request::base_repository};

const PROJECTION: &str = r#"query MobileGit($bo:String!,$br:String!,$ho:String!,$hr:String!,$b:String!,$h:String!,$name:String!){
 viewer{login id}
 base:repository(owner:$bo,name:$br){
  id nameWithOwner defaultBranchRef{name target{oid}} ref(qualifiedName:$b){name target{oid}}
  pullRequests(states:[OPEN],headRefName:$name,first:50){
   pageInfo{hasNextPage}
   nodes{number url baseRefName baseRefOid headRefName headRefOid headRepository{id} baseRepository{id}}
  }
 }
 head:repository(owner:$ho,name:$hr){id nameWithOwner ref(qualifiedName:$h){name target{oid}}}
}"#;
const CREATE: &str = r#"mutation MobileCreate($input:CreatePullRequestInput!){
 createPullRequest(input:$input){pullRequest{
 number url baseRefName baseRefOid headRefName headRefOid headRepository{id} baseRepository{id}
 }}
}"#;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    guard: String,
    account: String,
    base_repository: String,
    head_repository: String,
    base_ref: String,
    head_ref: String,
    base_oid: String,
    head_oid: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pull {
    provider: String,
    server: String,
    base_repository: String,
    head_repository: String,
    number: u64,
    url: String,
    base_ref: String,
    head_ref: String,
    base_oid: String,
    head_oid: String,
    working_branch: String,
    account: String,
}
fn string(v: &Value) -> Result<String> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(Error::Destination)
}
fn git_ref(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 255
        && !v.starts_with('-')
        && !v.starts_with("refs/")
        && !v.contains("..")
        && !v.contains("@{")
        && !v.ends_with('.')
        && v.split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.') && !s.ends_with(".lock"))
        && !v.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}
fn pull(node: &Value, p: &Preview, branch: &str, base_id: &str, head_id: &str) -> Result<Pull> {
    let number = node["number"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= i64::MAX as u64)
        .ok_or(Error::Destination)?;
    let url = format!("https://github.com/{}/pull/{number}", p.base_repository);
    if node["url"] != url
        || node["headRepository"]["id"] != head_id
        || node["baseRepository"]["id"] != base_id
        || node["headRefName"] != p.head_ref
        || node["baseRefName"] != p.base_ref
        || node["headRefOid"] != p.head_oid
        || node["baseRefOid"] != p.base_oid
    {
        return Err(Error::Stale);
    }
    Ok(Pull {
        provider: "github".into(),
        server: "github.com".into(),
        base_repository: p.base_repository.clone(),
        head_repository: p.head_repository.clone(),
        number,
        url,
        base_ref: p.base_ref.clone(),
        head_ref: p.head_ref.clone(),
        base_oid: p.base_oid.clone(),
        head_oid: p.head_oid.clone(),
        working_branch: branch.into(),
        account: p.account.clone(),
    })
}

impl Checkout {
    /// A more specific `http.<url>` setting wins over a generic command-line
    /// override. Pin the exact destination and reject custom trust roots
    /// before adding credentials. Never return configuration values to a phone.
    pub(super) fn https_command(&self, url: &str) -> Result<std::process::Command> {
        let parsed = url::Url::parse(url).map_err(|_| Error::Destination)?;
        if parsed.scheme() != "https"
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || url.contains(['\r', '\n', '='])
        {
            return Err(Error::Destination);
        }
        let target = url.trim_end_matches('/');
        let verify = format!("http.{target}.sslVerify=true");
        let redirects = format!("http.{target}.followRedirects=false");
        let args = [
            "-c",
            "http.sslVerify=true",
            "-c",
            &verify,
            "-c",
            "http.followRedirects=false",
            "-c",
            &redirects,
        ];
        let mut probe = self.command(&args);
        probe.args(["config", "-z", "--get-urlmatch", "http", target]);
        let (ok, config) = run_bytes(&mut probe, self.deadline, &|| false, 128 * 1024)?;
        if !ok {
            return Err(Error::Destination);
        }
        let mut verified = false;
        for entry in config.split(|b| *b == 0) {
            match entry.split(|b| *b == b'\n').next() {
                Some(b"http.sslcainfo" | b"http.sslcapath") => return Err(Error::Destination),
                Some(b"http.sslverify") => verified = entry == b"http.sslverify\ntrue",
                _ => {}
            }
        }
        if !verified {
            return Err(Error::Destination);
        }
        let mut cmd = self.command(&args);
        // run_bytes also strips inherited GIT_* values. Cover curl and
        // OpenSSL's own overrides and case-insensitive Windows environments.
        for key in [
            "GIT_SSL_NO_VERIFY",
            "GIT_SSL_CAINFO",
            "GIT_SSL_CAPATH",
            "CURL_CA_BUNDLE",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ] {
            cmd.env_remove(key);
        }
        Ok(cmd)
    }

    fn github_remote(&self, remote: &str) -> Result<Repo> {
        if remote.is_empty()
            || remote.starts_with('-')
            || !remote
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            return Err(Error::Destination);
        }
        let url = self.value(&["remote", "get-url", "--all", remote])?;
        let push = self.value(&["remote", "get-url", "--push", "--all", remote])?;
        let repo = github_repo(&url)
            .filter(|v| v.server == Server::GitHub)
            .ok_or(Error::Destination)?;
        if url != push
            || url.contains(['\r', '\n'])
            || !(url.starts_with("https://github.com/")
                || url.starts_with("git@github.com:")
                || url.starts_with("ssh://git@github.com/"))
        {
            return Err(Error::Destination);
        }
        Ok(repo)
    }
    pub(super) fn remote(
        &self,
        r: &Request,
        status: &Status,
        current: &impl Fn() -> Result<()>,
    ) -> Result<Reply> {
        if !git_ref(&status.destination) {
            return Err(Error::Destination);
        }
        if r.action == Action::Fetch {
            let name = &status.remote;
            if name.is_empty()
                || name.starts_with('-')
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            {
                return Err(Error::Destination);
            }
            let url = self.value(&["remote", "get-url", "--all", name])?;
            if url.contains(['\n', '\r'])
                || !(url.starts_with("https://")
                    || url.starts_with("git@")
                    || url.starts_with("ssh://"))
            {
                return Err(Error::Destination);
            }
            self.status()?.validate(&r.snapshot)?;
            current()?;
            let refs = format!("refs/heads/*:refs/remotes/{name}/*");
            let mut cmd = if url.starts_with("https://") {
                self.https_command(&url)?
            } else {
                self.command(&[])
            };
            cmd.args([
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "--refmap=",
                name,
                &refs,
            ]);
            let (ok, _) = run_bytes(&mut cmd, self.deadline, &|| false, 128 * 1024)
                .map_err(|_| Error::Uncertain)?;
            return if ok {
                Ok(Reply::text(
                    "Fetched remote branches. Review the refreshed counts.",
                ))
            } else {
                Err(Error::Destination)
            };
        }
        if !self.github {
            return Err(Error::Destination);
        }
        let action = if r.action == Action::Preview {
            r.purpose.ok_or(Error::Invalid)?
        } else {
            r.action
        };
        let creation = action == Action::Create;
        if !matches!(action, Action::Create | Action::Publish | Action::Push) {
            return Err(Error::Invalid);
        }
        let remote = if creation { "origin" } else { &status.remote };
        let head = self.github_remote(remote)?;
        let (bo, br) = if creation {
            let base = base_repository(&self.repo.toplevel, self.deadline, &|| false)?;
            if base.server != Server::GitHub {
                return Err(Error::Destination);
            }
            if base.remote.name() == "upstream" {
                let target = self.github_remote("upstream")?;
                if target.owner != base.owner || target.name != base.repo {
                    return Err(Error::Destination);
                }
            }
            (base.owner, base.repo)
        } else {
            (head.owner.clone(), head.name.clone())
        };
        let h = if creation && !r.head.is_empty() {
            r.head.clone()
        } else {
            status.destination.clone()
        };
        if !git_ref(&h) || !r.base.is_empty() && !git_ref(&r.base) {
            return Err(Error::Invalid);
        }
        let token = ServerToken::github(Arc::new(sheprd_github::cli::token()?));
        let answer = sheprd_github::graphql(
            "mobile_git_preview",
            &token,
            PROJECTION,
            json!({"bo":bo,"br":br,"ho":head.owner,"hr":head.name,"b":format!("refs/heads/{}",if r.base.is_empty(){&h}else{&r.base}),"h":format!("refs/heads/{h}"),"name":h}),
            Duration::from_secs(25),
            || false,
            &mut None,
        )?;
        let data = &answer["data"];
        let b = &data["base"];
        let hp = &data["head"];
        let base_id = string(&b["id"])?;
        let head_id = string(&hp["id"])?;
        let base_repository = string(&b["nameWithOwner"])?;
        let head_repository = string(&hp["nameWithOwner"])?;
        if !base_repository.eq_ignore_ascii_case(&format!("{bo}/{br}"))
            || !head_repository.eq_ignore_ascii_case(&format!("{}/{}", head.owner, head.name))
        {
            return Err(Error::Stale);
        }
        let base = if r.base.is_empty() {
            &b["defaultBranchRef"]
        } else {
            &b["ref"]
        };
        let base_ref = string(&base["name"])?;
        let base_oid = string(&base["target"]["oid"])?;
        let head_oid = if hp["ref"].is_null() {
            String::new()
        } else {
            string(&hp["ref"]["target"]["oid"])?
        };
        if !oid(&base_oid)
            || !head_oid.is_empty() && (!oid(&head_oid) || hp["ref"]["name"] != h)
            || !r.base.is_empty() && r.base != base_ref
        {
            return Err(Error::Stale);
        }
        if creation && (head_oid.is_empty() || base_id == head_id && base_ref == h) {
            return Err(Error::Destination);
        }
        if action == Action::Publish && (!head_oid.is_empty() || !status.upstream.is_empty())
            || action == Action::Push
                && (head_oid.is_empty()
                    || head_oid != status.tip
                    || status.behind > 0
                    || status.ahead == 0)
        {
            return Err(Error::Stale);
        }
        let account = string(&data["viewer"]["login"])?;
        let guard = digest(serde_json::to_vec(&(
            action,
            &r.snapshot,
            &account,
            string(&data["viewer"]["id"])?,
            &base_id,
            &head_id,
            &base_ref,
            &h,
            &base_oid,
            &head_oid,
        ))?);
        let p = Preview {
            guard,
            account,
            base_repository,
            head_repository,
            base_ref,
            head_ref: h,
            base_oid,
            head_oid,
        };
        if creation {
            let list = &b["pullRequests"];
            if list["pageInfo"]["hasNextPage"] != false {
                return Err(Error::Limit);
            }
            for node in list["nodes"].as_array().ok_or(Error::Destination)? {
                if node["headRepository"]["id"] == head_id
                    && node["baseRefName"] == p.base_ref
                    && node["headRefName"] == p.head_ref
                {
                    return Ok(Reply {
                        pull: Some(pull(node, &p, &status.branch, &base_id, &head_id)?),
                        ..Reply::text("Open pull request found")
                    });
                }
            }
        }
        if r.action == Action::Preview {
            return Ok(Reply {
                preview: Some(p),
                ..Reply::default()
            });
        }
        if p.guard != r.guard {
            return Err(Error::Stale);
        }
        self.status()?.validate(&r.snapshot)?;
        current()?;
        if creation {
            if r.title.trim().is_empty() || r.title.len() > 256 || r.message.len() > 32768 {
                return Err(Error::Invalid);
            }
            let head_ref = if head_id == base_id {
                p.head_ref.clone()
            } else {
                format!("{}:{}", head.owner, p.head_ref)
            };
            let input = json!({"repositoryId":base_id,"headRepositoryId":head_id,"baseRefName":p.base_ref,
                "headRefName":head_ref,"title":r.title,"body":r.message,"draft":r.draft});
            let result = sheprd_github::graphql(
                "mobile_git_create",
                &token,
                CREATE,
                json!({"input":input}),
                Duration::from_secs(30),
                || false,
                &mut None,
            )
            .map_err(Error::Unconfirmed)?;
            let node = &result["data"]["createPullRequest"]["pullRequest"];
            return Ok(Reply {
                pull: Some(
                    pull(node, &p, &status.branch, &base_id, &head_id)
                        .map_err(|_| Error::Uncertain)?,
                ),
                ..Reply::text("Created pull request")
            });
        }
        self.push(status, &p, &token)
    }

    fn push(&self, status: &Status, p: &Preview, token: &ServerToken) -> Result<Reply> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use secrecy::ExposeSecret;
        // Only the validated HTTPS endpoint receives the viewer credential.
        // Never pass secrets in argv, expose them to the client, or follow redirects.
        let url = format!("https://github.com/{}.git", p.head_repository);
        let config = format!("remote.sheprd-verified.url={url}");
        if self.value(&[
            "-c",
            &config,
            "remote",
            "get-url",
            "--push",
            "--all",
            "sheprd-verified",
        ])? != url
            || self.value(&["ls-remote", "--get-url", &url])? != url
        {
            return Err(Error::Destination);
        }
        let reference = format!("refs/heads/{}", p.head_ref);
        let refspec = format!("{}:{reference}", status.head);
        let mut cmd = self.https_command(&url)?;
        cmd.args([
            "-c",
            "credential.helper=",
            "-c",
            "http.extraHeader=",
            "--config-env=http.https://github.com/.extraHeader=SHEPRD_GIT_AUTH",
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &url,
            &refspec,
        ])
        .env(
            "SHEPRD_GIT_AUTH",
            format!(
                "Authorization: Basic {}",
                STANDARD.encode(format!("x-access-token:{}", token.token.expose_secret()))
            ),
        );
        let (ok, _) = run_bytes(&mut cmd, self.deadline, &|| false, 128 * 1024)
            .map_err(Error::Unconfirmed)?;
        if !ok {
            return Err(Error::Uncertain);
        }
        let tracking = format!("refs/remotes/{}/{}", status.remote, status.destination);
        let expected = if status.tip.is_empty() {
            "0".repeat(status.head.len())
        } else {
            status.tip.clone()
        };
        if self
            .git(&["update-ref", &tracking, &status.head, &expected])
            .is_err()
        {
            return Ok(Reply::text(
                "Pushed. Fetch to refresh local tracking information.",
            ));
        }
        if status.upstream.is_empty()
            && self
                .git(&[
                    "branch",
                    &format!("--set-upstream-to={tracking}"),
                    "--",
                    &status.branch,
                ])
                .is_err()
        {
            return Ok(Reply::text("Published. Set the upstream on the computer."));
        }
        Ok(Reply::text("Pushed the reviewed commit"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fork_handoff_requires_both_repositories_and_exact_revisions() {
        let p = Preview {
            account: "bird".into(),
            guard: "confirmed".into(),
            base_repository: "nest/finch".into(),
            head_repository: "bird/finch".into(),
            base_ref: "main".into(),
            head_ref: "day".into(),
            base_oid: "c".repeat(40),
            head_oid: "b".repeat(40),
        };
        let node = json!({"number":42,"url":"https://github.com/nest/finch/pull/42",
            "baseRepository":{"id":"nest-id"},"headRepository":{"id":"bird-id"},
            "baseRefName":"main","headRefName":"day","headRefOid":p.head_oid,"baseRefOid":p.base_oid});
        let checked = |node: &Value| pull(node, &p, "day", "nest-id", "bird-id");
        let result = match checked(&node) {
            Ok(v) => v,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(result.head_repository, "bird/finch");
        assert_eq!(result.base_repository, "nest/finch");
        assert_eq!(result.account, "bird");
        for key in [
            "url",
            "baseRefOid",
            "headRefOid",
            "headRefName",
            "baseRefName",
            "baseRepository",
            "headRepository",
        ] {
            let mut changed = node.clone();
            changed[key] = json!("different");
            assert!(checked(&changed).is_err(), "{key}");
        }
    }
    #[test]
    fn branch_selection_is_literal() {
        assert!(git_ref("topic/add-alarm"));
        for reference in [
            "../other",
            "refs/tags/v1",
            "-u",
            "day:main",
            "@{u}",
            "a//b",
            "a b",
        ] {
            assert!(!git_ref(reference));
        }
    }
}
