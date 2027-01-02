package app.aitvaras.android.ui.chats

import androidx.annotation.DrawableRes
import app.aitvaras.android.R
import app.aitvaras.android.session.NewChat
import app.aitvaras.android.session.Place
import app.aitvaras.android.session.Session
import app.aitvaras.android.session.words
import app.aitvaras.android.ui.chat.title
import app.aitvaras.android.ui.drawable
import app.aitvaras.android.ui.settings.symbol
import app.aitvaras.android.ui.symbol
import app.aitvaras.tokens.AitvarasGlyph

/** Something the start page's field finds. */
class QuickHit(@param:DrawableRes val symbol: Int, val title: String, val detail: String, val open: () -> Unit)

object QuickHits {
    private const val MOST = 4
    private val gaps = Regex("\\s+")

    /** Those whose title has a word starting with each word of [query]. A sentence matches nothing, so the page stays calm. */
    fun <Hit> matching(query: String, all: List<Hit>, title: (Hit) -> String): List<Hit> {
        val words = query.lowercase().split(gaps).filter { it.isNotEmpty() }
        if (words.isEmpty()) return emptyList()
        return all.filter { hit ->
            val parts = title(hit).lowercase().split(gaps)
            words.all { word -> parts.any { it.startsWith(word) } }
        }.take(MOST)
    }

    /** Projects, chats, devices, places and actions, in this order. All of it is on the phone. */
    fun of(session: Session, chat: NewChat): List<QuickHit> = matching(chat.draft, all(session, chat)) { it.title }

    private fun all(session: Session, chat: NewChat): List<QuickHit> {
        /** What was typed was only to find this, unless it starts a chat already. */
        fun go(work: () -> Unit) = {
            if (!chat.starting) chat.draft = ""
            work()
        }

        fun leave(work: () -> Unit) = go {
            session.leaveNewChat()
            work()
        }
        val names = session.projects.rows.associate { it.id to it.name }
        return session.projects.rows.map { QuickHit(it.icon.drawable, it.name, "New chat in this project", go { chat.choose(it) }) } +
            session.allChats.filterNot { it.chat.archived }.map { row ->
                QuickHit(
                    AitvarasGlyph.of(row.chat.glyph).drawable, row.chat.title, listOfNotNull(names[row.chat.projectId], row.deviceName).joinToString(", "),
                    leave { session.open(row) },
                )
            } +
            session.devices.map { QuickHit(it.row.symbol, it.row.name, "Device", leave { session.showDevice(it) }) } +
            Place.entries.map { QuickHit(it.symbol, it.name, "Place", leave { session.show(it) }) } +
            QuickHit(R.drawable.sym_create_new_folder, "New project", "Action", leave { session.projectActions.startNew() })
    }
}
