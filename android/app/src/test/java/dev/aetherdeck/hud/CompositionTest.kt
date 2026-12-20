package dev.aetherdeck.hud

import kotlin.coroutines.EmptyCoroutineContext

fun main() {
    val changes = mutableListOf<List<HudNode>>()
    val tree = HudComposition(EmptyCoroutineContext) { changes.add(it) }
    for (pass in 0 until 16) {
        for (state in listOf(0, 2, 3, 1, 3, 2, 0, 1, 0)) {
            val controls = state and 1 != 0
            val editing = state and 2 != 0
            tree.display(controls, editing)
            val expected = buildList {
                add(HudNode.INPUT)
                if (controls) add(HudNode.DECK)
                if (editing) add(HudNode.DRAWER)
                add(HudNode.STATUS)
            }
            check(changes.last() == expected) { "Session layer order changed at state $state" }
            val count = changes.size
            repeat(120) { tree.display(controls, editing) }
            check(changes.size == count) { "Unchanged HUD triggered structural work" }
        }
    }
    tree.close()
    check(changes.last().isEmpty())
    println("Compose HUD passed 144 layout checks, 17280 unchanged updates and disposal")
}
