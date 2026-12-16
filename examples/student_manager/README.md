# Likha Database-Driven Student Manager (`examples/student_manager`)

A real-world SQLite CLI application validating Likha's:
- Bundled SQLite migrations, parameterized CRUD queries, and atomic transactions (`begin` / `commit` / `rollback`)
- Classes and inheritance (`Student(Person)` with `super.init(...)`)
- Input validation and error handling (`try ... catch`)
- File reading (`bulk-import <file.json>`) and writing (`export <file.json>`)
- Multi-module imports (`models.src`, `validator.src`, `repository.src`)
- Identical execution on both Interpreter (`likha run`) and VM (`likha run --vm --release`)

## Usage

```bash
cd examples/student_manager

likha run -- add "Ana Cruz" BSCS 2 3.85
likha run -- add "Marco Reyes" BSIT 3 3.2
likha run -- list
likha run -- search BSCS
likha run -- update 2 "Marco Reyes" BSIT 4 3.6
likha run -- stats
likha run -- export students_export.json
likha run -- delete 1
```

Override the SQLite URI via `LIKHA_STUDENT_MANAGER_DB` (e.g. `sqlite://my_students.db`).
