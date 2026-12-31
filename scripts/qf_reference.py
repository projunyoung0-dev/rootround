#!/usr/bin/env python3
"""Independent Python reference implementation of RootRound's matching math.

Used to cross-check the Rust contract (unit tests and live testnet preview)
and to explain the rules on the dashboard.

Rules (identical to contracts/rootround/src/qf.rs):

1. For each donor, only their *cumulative* donation to a project is rooted:
       root_sum(project) = Σ_donor isqrt(donor_total * 1e18)
   A donor's cumulative total counts toward matching once it is >= min_donation.
2. score(project) = root_sum^2.
3. match(project) = pool * score / Σ score  (floor), with
   - cap: no project gets more than pool * cap_bps / 10_000, excess redistributed
     proportionally among uncapped projects;
   - min_total: a project whose counted donations + matching < min_total gets
     no matching, and the allocation is redone without it.

This file only needs the Python standard library.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from math import isqrt
from typing import Dict, Iterable, List, Tuple

SCALE = 10**18


def sqrt_weight(amount: int) -> int:
    """floor(sqrt(amount * 1e18)) for amount >= 0."""
    if amount <= 0:
        return 0
    return isqrt(amount * SCALE)


@dataclass
class Project:
    pid: int
    name: str = ""
    donations: Dict[str, int] = field(default_factory=dict)  # donor -> total

    @property
    def donated(self) -> int:
        return sum(self.donations.values())

    def counted(self, min_donation: int) -> int:
        return sum(v for v in self.donations.values() if v >= min_donation)

    def root_sum(self, min_donation: int) -> int:
        return sum(sqrt_weight(v) for v in self.donations.values() if v >= min_donation)


def compute_matching(
    pool: int,
    cap_bps: int,
    min_total: int,
    counted: List[int],
    roots: List[int],
) -> List[int]:
    """Return matching per project (token base units)."""
    n = len(counted)
    alloc = [0] * n
    if pool <= 0 or n == 0:
        return alloc
    scores = [r * r for r in roots]
    if sum(scores) == 0:
        return alloc
    cap_limit = min(pool * cap_bps // 10_000, pool)
    eligible = [counted[i] > 0 and roots[i] > 0 for i in range(n)]
    if not any(eligible):
        return alloc

    while True:
        a = [0] * n
        active = list(eligible)
        remaining = pool
        while True:
            tscore = sum(scores[i] for i in range(n) if active[i])
            if tscore == 0 or remaining <= 0:
                break
            raw = [0] * n
            for i in range(n):
                if not active[i]:
                    continue
                v = remaining * scores[i] // tscore
                room = cap_limit - a[i]
                raw[i] = min(v, room)
            capped_any = False
            for i in range(n):
                if active[i] and raw[i] >= cap_limit - a[i]:
                    room = cap_limit - a[i]
                    a[i] = cap_limit
                    active[i] = False
                    remaining -= room
                    capped_any = True
            if capped_any:
                continue
            assigned = 0
            for i in range(n):
                if active[i]:
                    a[i] += raw[i]
                    assigned += raw[i]
                    active[i] = False
            remaining -= assigned
            break

        excluded_any = False
        if min_total > 0:
            for i in range(n):
                if eligible[i] and a[i] > 0 and counted[i] + a[i] < min_total:
                    eligible[i] = False
                    excluded_any = True
        if not excluded_any:
            alloc = a
            break
    return alloc


def preview(
    pool: int,
    cap_bps: int,
    min_donation: int,
    min_total: int,
    projects: Iterable[Project],
) -> List[Tuple[int, int, int, int]]:
    """Return rows of (project_id, donated, counted, matching)."""
    projects = list(projects)
    counted = [p.counted(min_donation) for p in projects]
    roots = [p.root_sum(min_donation) for p in projects]
    matching = compute_matching(pool, cap_bps, min_total, counted, roots)
    return [
        (p.pid, p.donated, counted[i], matching[i]) for i, p in enumerate(projects)
    ]


if __name__ == "__main__":
    # The worked example used in the tests and on the dashboard.
    pool = 1_000_000_000  # 100 XLM (7 decimals)
    projects = [
        Project(0, "Whale-backed", {"whale": 1_000_000_000}),
        Project(1, "Crowd-backed", {f"fan{i}": 250_000_000 for i in range(4)}),
        Project(2, "Small", {"one": 100_000_000}),
    ]
    for row in preview(pool, 10_000, 0, 0, projects):
        print(row)
