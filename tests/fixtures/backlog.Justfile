set quiet

# list entries
[no-cd, positional-arguments]
list *args:
  backlog list "$@"

# search note, location paths, id and tags
[no-cd, positional-arguments]
search *args:
  backlog search "$@"

# show an entry with the cited lines at the pinned commit
[no-cd, positional-arguments]
show *args:
  backlog show "$@"

# translate an entry's pinned locations to where they are at HEAD
[no-cd, positional-arguments]
locate *args:
  backlog locate "$@"

# create an entry
[no-cd, positional-arguments]
create *args:
  backlog create "$@"

# change an entry, or accept a hand edit with --adopt
[no-cd, positional-arguments]
edit *args:
  backlog edit "$@"

# mark entries resolved
[no-cd, positional-arguments]
resolve *args:
  backlog resolve "$@"

# reopen resolved entries
[no-cd, positional-arguments]
reopen *args:
  backlog reopen "$@"

# remove entries recorded by mistake
[no-cd, positional-arguments]
rm *args:
  backlog rm "$@"

# list the tag vocabulary, or the tags that match paths with --of
[no-cd, positional-arguments]
tags *args:
  backlog tags "$@"

# validate the backlog
[no-cd, positional-arguments]
check *args:
  backlog check "$@"

# recreate the missing pin refs of the entries in this checkout
[no-cd, positional-arguments]
repair-refs *args:
  backlog repair-refs "$@"

# delete pin refs that nothing names any more
[no-cd, positional-arguments]
gc-refs *args:
  backlog gc-refs "$@"

# upgrade the config and entries to the latest schema (and convert a Nushell repository)
[no-cd, positional-arguments]
migrate *args:
  backlog migrate "$@"
