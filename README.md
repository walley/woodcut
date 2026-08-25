# woodcut

Minimal-waste cutting planner for wood planks (1D cutting-stock optimizer).

You tell it:

- the **plank length**,
- **how many planks** you have,
- the **saw kerf** (blade width, optional),
- the **pieces you need** (lengths, with quantities),

and it computes a cutting plan that uses **as few planks as possible** —
which, for identical planks, is exactly the plan with the least waste.
The plan is either **provably optimal** or the best one found within a
built-in search limit.

## Build

```sh
cargo build --release
```

The binary is `target/release/woodcut`.

## Usage

Interactive (asks for everything):

```sh
woodcut
```

Or pass everything as arguments:

```sh
woodcut -l 2400 -n 6 -k 3 -p "1200 2x800 600 3x450 300"
```

| Option            | Meaning                                             |
|-------------------|-----------------------------------------------------|
| `-l, --length`    | length of one plank (any unit — be consistent)      |
| `-n, --planks`    | number of planks you have                           |
| `-k, --kerf`      | saw kerf / blade width (default `0`)                |
| `-p, --pieces`    | pieces list: `1200 2x800 3x450` (`NxL` = N of L)    |

The piece list accepts spaces or commas as separators and `NxL` / `N*L`
shorthand for repeated pieces. Fractional lengths (e.g. `610.5`) work too.

## Output

```
Plank  1: [######################################################..]
          cuts: 1200 + 800 + 300
          used 2300 (+ 9 kerf) -> offcut 91
...
===== SUMMARY =====
  pieces total : 5050
  kerf loss    : 24
  offcut waste : 2126 (29.5% of the used planks)
  planks       : 3 needed / 6 available -> 3 full plank(s) left over
  optimality   : proven minimum — no plan with less waste exists
```

- `#` = piece, `|` = kerf, `.` = offcut (waste)
- warns when your planks are not enough, and says by how many
- tells you how many full planks remain unused

## How it works

1. **Best-Fit Decreasing** heuristic produces a good plan instantly.
2. **Branch-and-bound** search then tries to do better, using a
   material lower bound (`ceil(total / plank length)`) plus symmetry
   pruning, with node/time limits as a safety net for huge inputs.
3. If the search exhausts the space or reaches the lower bound, the
   result is reported as *proven minimum*; otherwise *best found*.

Kerf model: one cut per piece, i.e. a plank holding pieces `p1..pn`
consumes `sum(pi) + n * kerf`.
