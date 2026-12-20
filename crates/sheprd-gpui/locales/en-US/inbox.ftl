# The floating inbox: a small panel over any app with the agents waiting for
# the user, and those that finished.
inbox-title = Inbox
# Headings of the list of agents.
inbox-waiting = Waiting for you
inbox-finished = Finished
inbox-empty = Nobody is waiting
# Under "Nobody is waiting".
inbox-working =
    { $count ->
        [0] No agent is working
        [one] { $count } agent is working
       *[other] { $count } agents are working
    }
# In place of a question Sheprd cannot show or answer here.
inbox-waits-in-chat = It waits in its chat
inbox-waits-in-terminal = It waits in its terminal
inbox-open = Open
inbox-open-chat = Open chat
inbox-open-terminal = Open terminal
# Beside the answer picked, while it can still be taken back.
inbox-sending = Sending…
# A press that sent nothing.
inbox-moved-on = Nothing was sent: this agent has moved on.
# The space bar, in a shortcut such as Ctrl+Alt+Space.
inbox-key-space = Space
# Added to the shortcut's description in Settings when it does not work.
inbox-shortcut-invalid = This shortcut cannot be used. Pick another one.
inbox-shortcut-taken = Another app already uses this shortcut. Pick another one.
inbox-shortcut-unsupported = This desktop does not let apps take shortcuts. In its own keyboard settings, add one that runs “sheprd run floating_inbox”.
