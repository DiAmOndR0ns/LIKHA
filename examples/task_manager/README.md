# Likha CLI Task Manager (`examples/task_manager`)

A real-world command-line task management application validating Likha's:
- Package dependencies (`likha.toml` path dependency `task_validation`)
- Classes, inheritance (`Task(Entity)`), and `super.init(...)`
- Closures (`make_status_predicate`, `board.filter_tasks(fn(t): ...)`)
- Standard library (`collections`, `datetime`, JSON, file I/O, `args()`, `env_get()`)
- Error handling & corrupt-file recovery (`try ... catch`)
- Identical execution on both Interpreter (`likha run`) and VM (`likha run --vm --release`)

## Usage

```bash
cd examples/task_manager
likha install

likha run -- add "Write compatibility tests" high
likha run -- add "Update documentation" low
likha run -- list
likha run -- done 1
likha run -- update 2 "Finalize v2.1 documentation" medium
likha run -- stats
likha run -- export tasks_report.md
likha run -- delete 2
```

Run on the optimized VM with identical behavior:
```bash
likha run --vm --release -- list
```

Override the JSON data file path via `LIKHA_TASK_DB`.
