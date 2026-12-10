# A task dashboard in final Moth syntax

This worked example targets the accepted end state of `moth-new-syntax`,
including the queued Custom Types, constrained closures and declared-region
work. It is a design example, not an executable Alpha fixture. Generic
declarations keep the accepted `type` spelling. The separate generic redesign
is not assumed here.

The program imports time entries into an active task, keeps an independent
before snapshot and builds an HTML report. Invalid entries become report
messages while valid entries update the task. A retained callback controls
how rows are presented. All input is seeded in memory so the example needs no
invented file, network or browser API.

## Project configuration

`@config.moth`:

```moth
project #= (
    name = "task_dashboard",
)

html #= ()
```

## Program

`@entry.moth`:

```moth
minutes_in_hours #{
    hours I32 -> I32
:
    return hours * 60
}

default_budget #= minutes_in_hours(1)
report_defaults #= (
    title = "Task review",
    prefix = "Team",
    show_problems = true,
)
list_item #= [$html:<li>[$slot]</li>]

Task = (
    id I32,
    title [Char],
    assignee [Char]? = none,
    options = (
        budget I32 = default_budget,
        urgent Bool = false,
    ),
:
    Queued,
    Active = (spent I32 = 0),
    Blocked = (reason [Char]),
    Done = (spent I32),
)

SUMMARY = {
    summary {This -> [Char]},
}

summary {
    this Task -> [Char]
:
    state_text = if this {
        case Queued:
            then "queued"
        case Active |spent| if spent > this.options.budget:
            then [:over budget ([spent] minutes)]
        case Active |spent|:
            then [:active ([spent]/[this.options.budget] minutes)]
        case Blocked |reason|:
            then [:blocked: [reason]]
        case Done |spent|:
            then [:done ([spent] minutes)]
    }

    attention = if {
        case this is Blocked:
            then "needs help"
        case this.options.urgent:
            then "urgent"
        else:
            then "normal"
    }

    person = if this.assignee is |assigned| then assigned else "unassigned"
    return [:[this.id]. [this.title] - [state_text] - [person] - [attention]]
}

Task must SUMMARY

summaries type Item is SUMMARY {
    items [Item] -> [[Char]]
:
    return [loop items |item|:
        [item.summary()]
    ]
}

logged_minutes {
    this Task -> I32
:
    return if this {
        case Active |spent|:
            then spent
        case Done |spent|:
            then spent
        else:
            then 0
    }
}

record_time {
    this ~Task, raw [Char] -> Error!
:
    amount I32 = cast raw
    if amount <= 0 {
        return! Error("Minutes must be positive")
    }

    if this {
        case Active |~spent|:
            ~spent += amount
        else:
            return! Error("Only active tasks accept time entries")
    }
}

apply_time_entries {
    task ~Task,
    entries [[Char]],
    -> I32, [[Char]], Error!
:
    accepted ~= 0
    problems ~[[Char]] = []

    loop entries |raw, index| {
        ~task.record_time(raw) catch |err| {
            ~problems.push([:Entry [index + 1]: [err.message]])
            continue
        }
        ~accepted += 1
    }

    return accepted, problems
}

totals_by_assignee {
    items [Task] -> [[Char] = I32], Error!
:
    totals ~[[Char] = I32] = [=]
    loop items |item| {
        person = if item.assignee is |assigned| then assigned else "unassigned"
        previous = totals.get(person) catch then 0
        updated = previous + item.logged_minutes()
        ~totals.set(person, updated)!
    }
    return totals
}

Presenter = (
    format {line [Char], marker [Char] = "* " -> [Char]},
)

make_presenter {
    format_line {line [Char], marker [Char] -> [Char]} into return,
    -> Presenter
:
    return Presenter(format_line)
}

render_report {
    heading [Char],
    items [Task],
    presenter Presenter,
    accepted I32,
    problems [[Char]],
    show_problems Bool,
    -> [Char], Error!
:
    $region scratch
    {
        lines [[Char]] into scratch = summaries(items)
        totals [[Char] = I32] into scratch = totals_by_assignee(items)!
        priya_minutes = totals.get("Priya") catch then 0

        return [$html:
            <h1>[heading]</h1>
            <p>Accepted: [accepted]. Rejected: [problems.length()].</p>
            <p>Priya has logged [priya_minutes] minutes.</p>
            <ul>
                [loop lines |line|:
                    [list_item:[presenter.format(line)]]
                ]
            </ul>
            [if show_problems:
                <h2>Rejected entries</h2>
                <ul>
                    [loop problems |problem|:
                        [list_item:[problem]]
                    ]
                </ul>
            ]
        ]
    }
}

run_settings ~= report_defaults
~run_settings.title = "Friday review"

current_task ~= Task::Active(
    id = 1,
    title = "Ship the dashboard",
    assignee = "Priya",
    options = (budget = 30),
)
before = copy current_task

raw_minutes [[Char]] = ["15", "bad", "20", "-5"]
accepted_count, issue_lines = apply_time_entries(~current_task, raw_minutes)!

waiting_task = Task::Queued(2, "Review the parser", assignee = "Rob")
blocked_task = Task::Blocked(
    id = 3,
    title = "Publish the examples",
    assignee = "Emmy",
    options = (urgent = true),
    reason = "Waiting for review",
)
finished_task = Task::Done(4, "Write migration notes", assignee = "Priya", spent = 25)
board_tasks = [current_task, waiting_task, blocked_task, finished_task]

row_presenter = make_presenter({line_text, bullet:
    if line_text is "" {
        return ""
    }
    return [:[bullet][run_settings.prefix]: [line_text]]
})

page = render_report(
    run_settings.title,
    board_tasks,
    row_presenter,
    accepted_count,
    issue_lines,
    run_settings.show_problems,
)!

$runtime
[$html:<p>Before import: [before.logged_minutes()] minutes.</p>]
$runtime
[..page]
```

## Expected result

The accepted entries add 15 and 20 minutes. The invalid integer and negative
entry produce two messages. The report shows two accepted entries, two
rejections and 60 minutes for Priya across the active and finished tasks.
The active task exceeds its 30-minute budget. The independent `before`
snapshot still contains zero logged minutes.

The report contains these rows, apart from HTML layout:

```text
* Team: 1. Ship the dashboard - over budget (35 minutes) - Priya - normal
* Team: 2. Review the parser - queued - Rob - normal
* Team: 3. Publish the examples - blocked: Waiting for review - Emmy - needs help
* Team: 4. Write migration notes - done (25 minutes) - Priya - normal
```

## Interacting features

- **One nominal type, several representations.** Every task has the common
  fields. Only active and finished tasks have `spent`, and methods reach it
  through patterns. The mutable capture writes into the caller's active task.
- **Recursive defaults and anonymous values.** Omitting `options` uses both
  child defaults. Supplying `(budget = 30)` keeps `urgent = false`. The
  constant settings materialise as a mutable runtime value of the same hidden
  nominal type.
- **Ordinary failure and control flow.** The error-only receiver materialises
  cast and checked-arithmetic failure as `Error`. The batch handler records
  that error and continues its enclosing loop. Successful earlier updates
  stay committed.
- **Static traits and generic code.** `summaries` requires only `SUMMARY` and
  returns a typed sequence. Each iteration contributes one text value to
  `[[Char]]`. Inside the report body, the same text composes character by
  character. The direct entry fragment uses `[..page]` to spread the page
  once. An ordinary `[page]` would instead store one whole page in a list.
- **Retained contextual callbacks.** `into return` permits the receiving
  function to store its callback in the returned presenter. The literal binds
  both inputs and captures settings read-only. The default marker belongs to
  the stored field and is applied when `presenter.format(line)` runs.
- **Explicit lifetime control.** `$region scratch` labels the following plain
  scope. Only the temporary sequence and map use `into scratch`. The returned
  template creates independent text under ordinary ownership, so it can leave
  the scope while the region reclaims its storage. The plain scope preserves
  the function's `return` target. Returning `lines`, `totals` or a borrowed
  region-owned projection directly is rejected.
- **Shared reads with explicit copies.** The map lookup's alias ends when
  `updated` is calculated, before `set` mutates the map. The before snapshot
  uses `copy` because it must survive later task mutation independently.
- **Entry output is explicit.** Returned templates are ordinary values. The
  two direct entry fragments annotated with source `$runtime` publish the runtime result in source
  order after successful entry completion.

The [final syntax](moth-surface-syntax-design.md) links the canonical references
that own exact semantics. This example combines them without adding language
rules. Implementation should first preserve focused
acceptance cases, then enable this integration scenario once its dependencies
have landed.
