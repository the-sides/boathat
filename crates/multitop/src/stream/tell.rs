//! What the client says to a running agent on its stdin: the size of the
//! panel it samples for, and whether to group processes by T3 Code thread.

use super::PacketStream;

impl PacketStream {
    /// Tell the agent the size of the panel it samples for, when that is not
    /// what it was last told.
    ///
    /// The agent decides how many process rows to send, and it can only fit
    /// them to a panel whose size it knows; the user resizes the terminal
    /// whenever they like (roadmap M2). Called once the agent has spoken --
    /// before that, bytes on this stdin reach the bootstrap `sh`, which reads
    /// its script from it. A write that fails is not recorded, so it is tried
    /// again with the next frame; an agent too old to know the line reads it
    /// and throws it away.
    pub async fn tell_size(&mut self, (cols, lines): (u16, u16)) {
        use tokio::io::AsyncWriteExt;
        if self.told == Some((cols, lines)) {
            return;
        }
        let Some(stdin) = self.child.stdin.as_mut() else {
            return;
        };
        let line = multitop_agent::stdin_watch::size_line(cols, lines);
        if stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok() {
            self.told = Some((cols, lines));
        }
    }

    /// Ask the agent to group processes by T3 Code thread, or to stop, when
    /// that is not what it was last asked. Under the same rules as
    /// `tell_size`: after the agent has spoken, retried if the write fails,
    /// and thrown away by an agent too old to know the line. An agent that is
    /// never asked never groups, which is every agent on a machine without
    /// T3 Code.
    pub async fn tell_groups(&mut self, on: bool) {
        use tokio::io::AsyncWriteExt;
        if self.told_groups == on {
            return;
        }
        let Some(stdin) = self.child.stdin.as_mut() else {
            return;
        };
        let line = multitop_agent::stdin_watch::groups_line(on);
        if stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok() {
            self.told_groups = on;
        }
    }
}
