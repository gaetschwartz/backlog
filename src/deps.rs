use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use crate::entry::EntryId;
use crate::schema::Entry;

pub fn resolved_ids(entries: &[Entry]) -> HashSet<EntryId> {
    entries
        .iter()
        .filter(|e| e.resolution.is_some())
        .map(|e| e.id.clone())
        .collect()
}

pub fn has_open_blocker(entry: &Entry, resolved: &HashSet<EntryId>) -> bool {
    entry.blocked_by.iter().any(|b| !resolved.contains(b))
}

pub fn blocks(entries: &[Entry], id: &EntryId) -> Vec<EntryId> {
    let mut found: Vec<EntryId> = entries
        .iter()
        .filter(|e| e.id != *id && e.blocked_by.contains(id))
        .map(|e| e.id.clone())
        .collect();
    found.sort();
    found.dedup();
    found
}

pub fn dependents_of(entries: &[Entry], id: &EntryId, ignoring: &[EntryId]) -> Vec<EntryId> {
    blocks(entries, id)
        .into_iter()
        .filter(|d| !ignoring.contains(d))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Visiting,
    Done,
}

struct Walk<'a> {
    graph: &'a BTreeMap<&'a EntryId, BTreeSet<&'a EntryId>>,
    marks: BTreeMap<&'a EntryId, Mark>,
    stack: Vec<&'a EntryId>,
    cycles: BTreeSet<Vec<EntryId>>,
}

impl<'a> Walk<'a> {
    fn visit(&mut self, node: &'a EntryId) {
        self.marks.insert(node, Mark::Visiting);
        self.stack.push(node);
        if let Some(next) = self.graph.get(node) {
            for &target in next {
                if target == node {
                    continue;
                }
                match self.marks.get(target) {
                    None => self.visit(target),
                    Some(Mark::Visiting) => self.record(target),
                    Some(Mark::Done) => {}
                }
            }
        }
        self.stack.pop();
        self.marks.insert(node, Mark::Done);
    }

    fn record(&mut self, start: &EntryId) {
        let Some(from) = self.stack.iter().position(|n| *n == start) else {
            return;
        };
        let mut cycle: Vec<EntryId> = self.stack[from..].iter().map(|n| (*n).clone()).collect();
        let smallest = cycle
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.cmp(b.1))
            .map_or(0, |(i, _)| i);
        cycle.rotate_left(smallest);
        self.cycles.insert(cycle);
    }
}

/// Each cycle is rotated to start at its smallest id; self-references are not cycles here.
pub fn find_cycles(entries: &[Entry]) -> Vec<Vec<EntryId>> {
    let mut graph: BTreeMap<&EntryId, BTreeSet<&EntryId>> = BTreeMap::new();
    let known: HashSet<&EntryId> = entries.iter().map(|e| &e.id).collect();
    for entry in entries {
        let targets = graph.entry(&entry.id).or_default();
        targets.extend(entry.blocked_by.iter().filter(|b| known.contains(b)));
    }
    let mut walk = Walk {
        graph: &graph,
        marks: BTreeMap::new(),
        stack: Vec::new(),
        cycles: BTreeSet::new(),
    };
    for &node in graph.keys() {
        if !walk.marks.contains_key(node) {
            walk.visit(node);
        }
    }
    walk.cycles.into_iter().collect()
}

/// The shortest cycle through `id`, rotated to start at its smallest id; self-references are not cycles here.
pub fn cycle_through<'a>(entries: &'a [Entry], id: &'a EntryId) -> Option<Vec<EntryId>> {
    let by_id: BTreeMap<&EntryId, &Entry> = entries.iter().map(|e| (&e.id, e)).collect();
    let start = by_id.get(id)?;
    let mut parent: BTreeMap<&EntryId, &EntryId> = BTreeMap::new();
    let mut queue: VecDeque<&EntryId> = VecDeque::new();
    let mut seen: HashSet<&EntryId> = HashSet::from([id]);
    let mut closing: Option<&EntryId> = None;
    let blockers = |entry: &'a Entry| -> BTreeSet<&'a EntryId> {
        entry
            .blocked_by
            .iter()
            .filter(|b| by_id.contains_key(b))
            .collect()
    };
    for next in blockers(start) {
        if next != id && seen.insert(next) {
            parent.insert(next, id);
            queue.push_back(next);
        }
    }
    'search: while let Some(node) = queue.pop_front() {
        for next in blockers(by_id[node]) {
            if next == id {
                closing = Some(node);
                break 'search;
            }
            if seen.insert(next) {
                parent.insert(next, node);
                queue.push_back(next);
            }
        }
    }
    let mut cycle = vec![id.clone()];
    let mut tail = Vec::new();
    let mut at = closing?;
    while at != id {
        tail.push(at.clone());
        at = parent[at];
    }
    cycle.extend(tail.into_iter().rev());
    let smallest = cycle
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.cmp(b.1))
        .map_or(0, |(i, _)| i);
    cycle.rotate_left(smallest);
    Some(cycle)
}

/// Problems describing a cycle through `id`, in the wording `check` uses plus the blocker to drop.
pub fn cycle_problems(cycle: &[EntryId], id: &EntryId) -> Vec<String> {
    let path: Vec<&str> = cycle.iter().map(EntryId::as_str).collect();
    let mut problems = vec![format!(
        "blocked_by: dependency cycle {} -> {}",
        path.join(" -> "),
        path[0]
    )];
    if let Some(at) = cycle.iter().position(|n| n == id) {
        let next = &cycle[(at + 1) % cycle.len()];
        problems.push(format!(
            "drop {next} from the blocked_by of {id} to break it"
        ));
    }
    problems
}
