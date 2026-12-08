package com.example

object Broken {
  def broken(): Int = {
    val text: Int = "not an int"
    text + undefinedFunction()
  }
}
