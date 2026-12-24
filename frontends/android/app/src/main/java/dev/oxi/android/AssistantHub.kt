package dev.oxi.android

import android.content.Context
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.InetSocketAddress
import java.net.Socket

internal fun hubOrder(servers: List<Server>, names: List<String>, aliases: Map<String, String>): List<Server> =
    names.mapNotNull { name ->
        servers.singleOrNull { aliases[it.id] == name }
            ?: servers.singleOrNull { it.host.equals(name, true) || it.name.equals(name, true) || it.id == name }
    }.distinctBy { it.id }

internal fun canFailOver(elapsed: Long, busy: Boolean) = !busy && elapsed >= 28_000L

/** Independent authenticated connection. Background checks must never replace a live project socket. */
internal class HubPeer(private val server: Server) : java.io.Closeable {
    private val socket = Socket()
    private var sequence = 0
    private val reader by lazy { socket.getInputStream().bufferedReader() }

    fun connect() {
        socket.soTimeout = 6000
        socket.connect(InetSocketAddress(server.host, server.port), 4000)
        call("daemon.hello", JSONObject().put("token", server.token).put("client", "android"))
    }

    fun call(method: String, params: JSONObject = JSONObject()): JSONObject {
        val id = ++sequence
        val line = JSONObject().put("id", id).put("method", method).put("params", params).toString()
        socket.getOutputStream().write((line + "\n").toByteArray())
        while (true) {
            val reply = JSONObject(reader.readLine() ?: error("Disconnected"))
            if (reply.optInt("id") != id || reply.has("method")) continue
            check(reply.isNull("error")) { reply.optString("error") }
            return reply.optJSONObject("result") ?: JSONObject()
        }
    }

    override fun close() = socket.close()
}

internal object AssistantHub {
    fun order(context: Context): List<Server> {
        val prefs = ServerStore.prefs(context)
        val servers = ServerStore.load(context)
        val names = JSONArray(prefs.getString("assistant_hosts", "[]"))
        val order = hubOrder(servers, List(names.length()) { names.getString(it) },
            servers.associate { it.id to prefs.getString("hub_alias:${it.id}", "").orEmpty() })
        return order.ifEmpty { listOfNotNull(ServerStore.active(context)) }
    }

    // A desktop SSH alias may differ from both the phone address and its label.
    // Learn aliases only from already paired endpoints in the same hub group.
    suspend fun discover(context: Context) {
        val prefs = ServerStore.prefs(context)
        val names = prefs.getString("assistant_hosts", null) ?: return
        val configured = JSONArray(names)
        if (configured.length() <= order(context).size) return
        for (server in ServerStore.load(context)) {
            if (prefs.contains("hub_alias:${server.id}")) continue
            val info = read(server) ?: continue
            if (JSONArray(info.hosts).toString() == names && info.alias.isNotEmpty()) {
                prefs.edit().putString("hub_alias:${server.id}", info.alias).apply()
            }
        }
    }

    fun remember(context: Context, server: String, info: AssistantInfo) {
        if (info.hosts.isEmpty()) return
        if (info.fallback && ServerStore.prefs(context).contains("assistant_hosts")) {
            ServerStore.prefs(context).edit().putString("hub_alias:$server", info.alias).apply()
            return
        }
        ServerStore.prefs(context).edit()
            .putString("assistant_hosts", JSONArray(info.hosts).toString())
            .putString("hub_alias:$server", info.alias).apply()
    }

    suspend fun read(server: Server): AssistantInfo? = withContext(Dispatchers.IO) {
        try {
            HubPeer(server).use { it.connect(); parseAssistant(it.call("assistant.get")) }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) { null }
    }

    suspend fun reconcile(primary: Server, fallback: Server) = withContext(Dispatchers.IO) {
        HubPeer(primary).use { hub ->
            HubPeer(fallback).use { peer ->
                hub.connect()
                peer.connect()
                val main = parseAssistant(hub.call("assistant.get"))
                val secondary = parseAssistant(peer.call("assistant.get"))
                check(!main.fallback && secondary.fallback && main.hosts.isNotEmpty() && main.hosts == secondary.hosts)
                val delta = peer.call("assistant.sync_export")
                check(delta.getBoolean("fallback_mode"))
                hub.call("assistant.sync_import", JSONObject().put("snapshot", delta))
                val snapshot = hub.call("assistant.sync_export")
                peer.call("assistant.sync_import", JSONObject().put("snapshot", snapshot)
                    .put("expected_revision", delta.getString("revision")))
            }
        }
    }
}
