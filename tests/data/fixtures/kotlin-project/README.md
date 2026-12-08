# kotlin-project

A minimal Kotlin project fixture used by the analyzer integration/e2e tests.

- `src/main/kotlin/com/example/Main.kt` — compiles cleanly.
- `src/main/kotlin/com/example/Broken.kt` — intentionally contains a type
  mismatch and an unresolved reference, used to exercise `KotlinParser` against
  real `kotlinc` output.
