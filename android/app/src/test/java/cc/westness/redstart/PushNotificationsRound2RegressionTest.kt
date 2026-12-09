package cc.westness.redstart

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class PushNotificationsRound2RegressionTest {

    @Before
    fun setUp() {
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        app.getSharedPreferences("redstart_push_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @Test
    fun resolveHostSessionRoute_treatsActiveHostServerHostIdAsActiveHost() {
        val host1 = SavedHostProfile(
            id = "local-h1",
            serverHostId = "srv-uuid-1",
            name = "Workstation",
            baseUrl = "wss://box1.tail.ts.net/acp",
        )
        val host2 = SavedHostProfile(
            id = "local-h2",
            serverHostId = "srv-uuid-2",
            name = "Homelab",
            baseUrl = "wss://box2.tail.ts.net/acp",
        )
        val hosts = listOf(host1, host2)

        assertEquals(
            HostTargetResolver.HostSessionRoute.ActiveHost,
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", "srv-uuid-1"),
        )
        assertEquals(
            HostTargetResolver.HostSessionRoute.ActiveHost,
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", "local-h1"),
        )
        assertEquals(
            HostTargetResolver.HostSessionRoute.ActiveHost,
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", null),
        )
        assertEquals(
            HostTargetResolver.HostSessionRoute.ActiveHost,
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", "   "),
        )
        assertEquals(
            HostTargetResolver.HostSessionRoute.SwitchHost(host2),
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", "srv-uuid-2"),
        )
        assertEquals(
            HostTargetResolver.HostSessionRoute.SwitchHost(host2),
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", "local-h2"),
        )
        assertEquals(
            HostTargetResolver.HostSessionRoute.MissingHost,
            HostTargetResolver.resolveHostSessionRoute(hosts, "local-h1", "srv-uuid-deleted"),
        )
    }

    @Test
    fun openDeepLinkWithActiveServerHostId_routesInPlaceWithoutSpuriousReconnect() {
        val controller = Robolectric.buildActivity(Activity::class.java).create()
        val activity = controller.get()
        val prefs = activity.application.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        val host1 = SavedHostProfile(
            id = "local-h1",
            serverHostId = "srv-uuid-1",
            name = "Workstation",
            baseUrl = "wss://box1.tail.ts.net/acp",
            lastAgentId = "agy",
        )
        val host2 = SavedHostProfile(
            id = "local-h2",
            serverHostId = "srv-uuid-2",
            name = "Homelab",
            baseUrl = "wss://box2.tail.ts.net/acp",
            lastAgentId = "agy",
        )
        HostProfileStore.saveRegistry(
            prefs,
            HostRegistryState(activeHostId = host1.id, hosts = listOf(host1, host2)),
        )

        val vm = RedstartViewModel(activity.application)
        try {
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply {
                isAccessible = true
            }
            val pendingField = RedstartViewModel::class.java.getDeclaredField("pendingConnectActions").apply {
                isAccessible = true
            }
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply {
                isAccessible = true
            }
            val epoch = epochField.get(vm) as AtomicLong
            val pending = pendingField.get(vm) as PendingConnectActionCoordinator
            @Suppress("UNCHECKED_CAST")
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>

            stateFlow.value = stateFlow.value.copy(
                activeHostId = host1.id,
                activeAgentId = "agy",
                sessionId = "sess-1",
                url = "wss://box1.tail.ts.net/acp/agy",
            )
            epoch.set(42L)
            pending.markConnectStarted(epoch = 42L, clearPending = true)

            // 1. Deep link targeting the active host via serverHostId & same agent must NOT reconnect.
            val sameHostIntent = Intent(
                Intent.ACTION_VIEW,
                Uri.parse("redstart://open?host_id=srv-uuid-1&session_id=sess-2&agent_id=agy"),
            )
            IntentSecurityHelper.dispatchIncomingIntent(activity, sameHostIntent, vm)
            assertEquals("Active serverHostId must not tear down or reconnect WebSocket", 42L, epoch.get())
            assertEquals(host1.id, vm.state.value.activeHostId)
            assertEquals(
                PendingPostConnectAction.SelectSession("sess-2"),
                pending.takePendingBeforeSessionOpen(42L),
            )

            // 2. Deep link targeting the active host via serverHostId with a different agent switches agent on host1.
            val otherAgentIntent = Intent(
                Intent.ACTION_VIEW,
                Uri.parse("redstart://open?host_id=srv-uuid-1&session_id=sess-3&agent_id=qwen"),
            )
            IntentSecurityHelper.dispatchIncomingIntent(activity, otherAgentIntent, vm)
            assertEquals(host1.id, vm.state.value.activeHostId)
            assertEquals("wss://box1.tail.ts.net/acp/qwen", vm.state.value.url)
            val epochAfterAgentSwitch = epoch.get()
            assertTrue("Switching agent on active host should advance connectionEpoch", epochAfterAgentSwitch > 42L)

            // 3. Deep link targeting a different saved host via serverHostId switches hosts.
            val otherHostIntent = Intent(
                Intent.ACTION_VIEW,
                Uri.parse("redstart://open?host_id=srv-uuid-2&session_id=sess-9&agent_id=agy"),
            )
            IntentSecurityHelper.dispatchIncomingIntent(activity, otherHostIntent, vm)
            assertEquals(host2.id, vm.state.value.activeHostId)
            assertEquals("wss://box2.tail.ts.net/acp/agy", vm.state.value.url)
            val epochAfterHostSwitch = epoch.get()
            assertTrue("Switching hosts should advance connectionEpoch", epochAfterHostSwitch > epochAfterAgentSwitch)

            // 4. Deep link targeting a deleted/unknown serverHostId does not reconnect and surfaces a banner notice.
            val unknownHostIntent = Intent(
                Intent.ACTION_VIEW,
                Uri.parse("redstart://open?host_id=srv-uuid-missing&session_id=sess-404&agent_id=agy"),
            )
            IntentSecurityHelper.dispatchIncomingIntent(activity, unknownHostIntent, vm)
            assertEquals(epochAfterHostSwitch, epoch.get())
            assertEquals("Saved host is no longer available", vm.state.value.bannerMessage)
        } finally {
            TurnActionBridge.unregisterHandlers(vm)
            vm.onAppBackgrounded()
        }
    }
}
