# Library: the pictures, live pages, files, and links sent in every chat, on
# this computer and the ones it is connected to. Captions, file names,
# addresses, and chat, computer, and repository names are shown as they are.

library-title = Library
library-search = Search the library
library-reading = Reading the library…
library-failed = The library could not be read
library-empty = Nothing sent yet
library-empty-detail = Pictures, files, pages, and links that you and your agents send in chats are kept here.
library-no-match = Nothing matches
library-no-match-detail = Search for something else, or show every computer and repository.
library-host-failed = { $host } could not share its library. Update Sheprd there if it is older. ({ $error })

# The tabs.
library-all = All
library-media = Media
library-mockups = Mockups
library-files = Files
library-links = Links

# The filters. The last one shows while only one chat's items are listed.
library-all-computers = All computers
library-all-repositories = All repositories
library-anyone = Sent by anyone
library-from-agents = Sent by agents
library-from-me = Sent by me
library-one-chat = This chat only

# How pictures are drawn: with their captions, or smaller and alone.
library-captions = Captions
library-compact = Compact

# The days items are listed under; other days are shown as dates.
library-today = Today
library-yesterday = Yesterday

library-video = Video
library-live-page = HTML
library-untitled-picture = Picture
library-untitled-page = HTML page

# The selected item. Back returns to the list in a narrow window.
library-back = Back
library-show-chat = Show in Chat
library-open = Open
library-save = Save
library-copy = Copy
library-fetching = Fetching…
library-link-copied = Link copied
library-chat-closed = That chat is closed, or its computer is not connected.
library-purged = The file was purged. Its caption and thumbnail are kept.
library-sent-by = Sent by
library-you = You
library-chat = Chat
library-computer = Computer
library-repository = Repository
library-sent = Sent
library-shared = Shared
library-shared-times = { $count ->
        [one] { $count } time
       *[other] { $count } times
    }

# In a chat's side rail.
library-open-library = Open Library

# Removing the copies of old files, here and on the connected computers.
library-purge-open = Purge… ({ $size })
library-purge-title = Purge old files?
library-purge-detail = Removes the library’s own copies on every connected computer. Captions, thumbnails, and links stay, and so do the original files.
library-purge-age = { $days ->
        [365] Older than 1 year
       *[other] Older than { $days } days
    }
library-purge-counting = Counting on each computer…
library-purge-nothing = Nothing is that old.
library-purge-count = { $count ->
        [one] { $count } file, { $size }
       *[other] { $count } files, { $size }
    }
library-purge-silent = Not reached, so unchanged: { $hosts }.
library-purge-cancel = Cancel
library-purge-submit = Purge Files
library-purging = Purging old files…
library-purge-done = { $count ->
        [one] Purged { $count } file, { $size }.
       *[other] Purged { $count } files, { $size }.
    }
library-this-computer = this computer
library-viewer-actual = Actual size
library-viewer-fit = Fit
