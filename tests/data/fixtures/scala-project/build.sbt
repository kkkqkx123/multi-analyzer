ThisBuild / scalaVersion := "2.13.14"

lazy val root = (project in file("."))
  .settings(
    name := "scala-project",
    Compile / scalaSource := baseDirectory.value / "src/main/scala"
  )
