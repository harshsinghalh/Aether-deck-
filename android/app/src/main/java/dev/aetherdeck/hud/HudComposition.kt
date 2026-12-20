package dev.aetherdeck.hud

import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.Composable
import androidx.compose.runtime.ComposeNode
import androidx.compose.runtime.Composition
import androidx.compose.runtime.Recomposer
import kotlin.coroutines.CoroutineContext

/** The decoder surface is a sibling of this tree. Native view instances and
 * gesture state are owned by GameplayHud and never become Compose arguments. */
internal enum class HudNode { ROOT, INPUT, DECK, DRAWER, STATUS }

private class Layers(private val commit: (List<HudNode>) -> Unit) :
    AbstractApplier<HudNode>(HudNode.ROOT) {
    private val nodes = mutableListOf<HudNode>()

    override fun insertTopDown(index: Int, instance: HudNode) {
        check(current == HudNode.ROOT && index in 0..nodes.size && instance != HudNode.ROOT)
    }
    override fun insertBottomUp(index: Int, instance: HudNode) {
        nodes.add(index, instance)
    }
    override fun remove(index: Int, count: Int) {
        nodes.subList(index, index + count).clear()
    }
    override fun move(from: Int, to: Int, count: Int) {
        nodes.move(from, to, count)
    }
    override fun onClear() {
        nodes.clear()
        commit(emptyList())
    }
    override fun onEndChanges() {
        check(nodes.distinct().size == nodes.size)
        commit(nodes.toList())
    }
}

@Composable
private fun NativeLayer(node: HudNode) {
    ComposeNode<HudNode, Layers>(factory = { node }, update = { check(node != HudNode.ROOT) })
}

@Composable
private fun ControlPlane(controlsVisible: Boolean) {
    NativeLayer(HudNode.INPUT)
    if (controlsVisible) NativeLayer(HudNode.DECK)
}

@Composable
private fun SessionLayer(editing: Boolean) {
    if (editing) NativeLayer(HudNode.DRAWER)
    NativeLayer(HudNode.STATUS)
}

/** Apply only discrete changes synchronously on the UI thread. Nothing observes
 * touch positions, telemetry or frame callbacks, so no frame loop is needed. */
internal class HudComposition(context: CoroutineContext, commit: (List<HudNode>) -> Unit) :
    AutoCloseable {
    private val owner = Recomposer(context)
    private val tree = Composition(Layers(commit), owner)
    private var last = -1

    fun display(controlsVisible: Boolean, editing: Boolean) {
        val layout = (if (controlsVisible) 1 else 0) or (if (editing) 2 else 0)
        if (layout == last) return
        tree.setContent {
            ControlPlane(controlsVisible)
            SessionLayer(editing)
        }
        last = layout
    }

    override fun close() {
        tree.dispose()
        owner.cancel()
    }
}
