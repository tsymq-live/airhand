package app.airhand.android.host

import app.airhand.android.core.ServerState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class Viewer(
    val id: String,
    val key: String,
    val name: String,
    val ip: String,
    val safety: String,
    val justPaired: Boolean = false,
    val viewOnly: Boolean = false,
)

data class HostStatus(
    val running: Boolean = false,
    val code: String? = null,
    val server: ServerState = ServerState.Connecting,
    val viewers: List<Viewer> = emptyList(),
    val streaming: Boolean = false,
    val stoppedReason: String? = null,
    val audioProblem: String? = null,
    val hostKey: String? = null,
)

object HostState {
    private val _flow = MutableStateFlow(HostStatus())
    val flow: StateFlow<HostStatus> = _flow.asStateFlow()
    val value get() = _flow.value

    @Synchronized
    fun update(f: (HostStatus) -> HostStatus) {
        _flow.value = f(_flow.value)
    }
}
