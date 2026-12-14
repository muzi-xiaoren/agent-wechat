use super::*;

#[derive(clap::Args)]
pub(super) struct List {
    /// Chat ID from wx chats list.
    thread: String,
    /// Continue from the next-page cursor of the previous result.
    #[arg(long)]
    cursor: Option<String>,
    /// Return at most this many items.
    #[arg(long)]
    limit: Option<usize>,
    /// Include saved source and content as JSON. May contain private transport metadata. Requires read and media scopes.
    #[arg(long)]
    raw: bool,
}

#[derive(clap::Args)]
pub(super) struct Get {
    /// Message ID, or the chat ID when a message ID follows.
    thread_or_id: String,
    /// Message ID from wx messages list, checked to belong to the chat.
    id: Option<String>,
    /// Include saved source and content as JSON. May contain private transport metadata. Requires read and media scopes.
    #[arg(long)]
    raw: bool,
}

impl List {
    pub(super) async fn run(self, r: &Remote, output: Output) -> Result<()> {
        let page = r
            .get(&query(
                r.path(&format!("threads/{}/messages", encode(&self.thread)))?,
                &[
                    ("cursor", self.cursor),
                    ("limit", self.limit.map(|n| n.to_string())),
                    ("raw", self.raw.then(|| "true".into())),
                ],
            ))
            .await?;
        if self.raw {
            Output::new(true).print(&page)
        } else {
            output.messages(&page)
        }
    }
}

impl Get {
    pub(super) async fn run(self, r: &Remote, output: Output) -> Result<()> {
        let id = self.id.as_deref().unwrap_or(&self.thread_or_id);
        let path = r.path(&format!("messages/{}", encode(id)))?;
        let message = r
            .get(&query(path, &[("raw", self.raw.then(|| "true".into()))]))
            .await?;
        if self.id.is_some() && message["threadId"] != self.thread_or_id {
            bail!("message does not belong to selected thread");
        }
        if self.raw {
            Output::new(true).print(&message)
        } else {
            output.message(&message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_raw_flags_are_opt_in() {
        for verb in ["get", "list"] {
            for raw in [false, true] {
                let mut args = vec!["wx", "messages", verb, "id"];
                if raw {
                    args.push("--raw");
                }
                let Command::Messages { command } = Cli::try_parse_from(args).unwrap().command
                else {
                    panic!("unexpected command");
                };
                match command {
                    MessageCommand::Get(args) => assert_eq!(args.raw, raw),
                    MessageCommand::List(args) => assert_eq!(args.raw, raw),
                    _ => panic!("unexpected operation"),
                }
            }
        }
    }
}
