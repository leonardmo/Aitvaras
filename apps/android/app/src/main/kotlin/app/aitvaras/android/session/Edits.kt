package app.aitvaras.android.session

import uniffi.aitvaras_viewmodels.ApprovalCardView
import uniffi.aitvaras_viewmodels.ApprovalsPatch
import uniffi.aitvaras_viewmodels.ChatSummary
import uniffi.aitvaras_viewmodels.ChatsPatch
import uniffi.aitvaras_viewmodels.ProjectRow
import uniffi.aitvaras_viewmodels.ProjectsPatch

// Each keyed screen's patches as list edits: one function per screen.

fun ProjectsPatch.edit(): ListEdit<ProjectRow> = when (this) {
    is ProjectsPatch.Reset -> ListEdit.Reset(rows)
    is ProjectsPatch.Insert -> ListEdit.Insert(index.toInt(), row)
    is ProjectsPatch.Remove -> ListEdit.Remove(index.toInt())
    is ProjectsPatch.Update -> ListEdit.Update(index.toInt(), row)
}

fun ChatsPatch.edit(): ListEdit<ChatSummary> = when (this) {
    is ChatsPatch.Reset -> ListEdit.Reset(chats)
    is ChatsPatch.Insert -> ListEdit.Insert(index.toInt(), chat)
    is ChatsPatch.Remove -> ListEdit.Remove(index.toInt())
    is ChatsPatch.Update -> ListEdit.Update(index.toInt(), chat)
}

fun ApprovalsPatch.edit(): ListEdit<ApprovalCardView> = when (this) {
    is ApprovalsPatch.Reset -> ListEdit.Reset(cards)
    is ApprovalsPatch.Insert -> ListEdit.Insert(index.toInt(), card)
    is ApprovalsPatch.Remove -> ListEdit.Remove(index.toInt())
    is ApprovalsPatch.Update -> ListEdit.Update(index.toInt(), card)
}
