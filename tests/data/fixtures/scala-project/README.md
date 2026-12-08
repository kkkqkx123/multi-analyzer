# scala-project

A minimal Scala project fixture used by the analyzer integration/e2e tests.

- `src/main/scala/com/example/App.scala` — compiles cleanly.
- `src/main/scala/com/example/Broken.scala` — intentionally contains a type
  mismatch and an unresolved reference, used to exercise `ScalaParser` against
  real `scalac` output.
