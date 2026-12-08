package com.example

fun broken(): Int {
    val text: Int = "this is not an int"
    return text + undefinedFunction()
}
