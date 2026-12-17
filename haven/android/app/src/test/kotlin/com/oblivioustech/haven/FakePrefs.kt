package com.oblivioustech.haven

import android.content.SharedPreferences

/**
 * Typed reads throw on a type mismatch, as Android's implementation does; an
 * edit writes and removes what the native side writes and removes (booleans,
 * ints, longs and a string set), and [commits] counts the edits committed (an
 * applied one is not counted).
 */
internal class FakePrefs(initial: Map<String, Any>) : SharedPreferences {
    private val values = initial.toMutableMap()
    var commits = 0
        private set

    override fun getAll(): Map<String, *> = values

    override fun getString(key: String, defValue: String?): String? =
        values[key]?.let { it as String } ?: defValue

    @Suppress("UNCHECKED_CAST")
    override fun getStringSet(key: String, defValues: Set<String>?): Set<String>? =
        values[key]?.let { it as Set<String> } ?: defValues

    override fun getInt(key: String, defValue: Int): Int = values[key]?.let { it as Int } ?: defValue

    override fun getLong(key: String, defValue: Long): Long = values[key]?.let { it as Long } ?: defValue

    override fun getFloat(key: String, defValue: Float): Float =
        values[key]?.let { it as Float } ?: defValue

    override fun getBoolean(key: String, defValue: Boolean): Boolean =
        values[key]?.let { it as Boolean } ?: defValue

    override fun contains(key: String): Boolean = values.containsKey(key)

    override fun edit(): SharedPreferences.Editor = Editor()

    override fun registerOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener,
    ) = Unit

    override fun unregisterOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener,
    ) = Unit

    private inner class Editor : SharedPreferences.Editor {
        private val pending = mutableMapOf<String, Any>()
        private val removed = mutableSetOf<String>()

        override fun putBoolean(key: String, value: Boolean): SharedPreferences.Editor = put(key, value)

        override fun putInt(key: String, value: Int): SharedPreferences.Editor = put(key, value)

        override fun putLong(key: String, value: Long): SharedPreferences.Editor = put(key, value)

        override fun putStringSet(key: String, value: Set<String>?): SharedPreferences.Editor =
            put(key, checkNotNull(value).toSet())

        override fun remove(key: String): SharedPreferences.Editor {
            removed += key
            pending -= key
            return this
        }

        override fun commit(): Boolean {
            values -= removed
            values.putAll(pending)
            commits += 1
            return true
        }

        override fun apply() {
            values -= removed
            values.putAll(pending)
        }

        override fun putString(key: String, value: String?) = throw UnsupportedOperationException()

        override fun putFloat(key: String, value: Float) = throw UnsupportedOperationException()

        override fun clear() = throw UnsupportedOperationException()

        private fun put(key: String, value: Any): SharedPreferences.Editor {
            removed -= key
            pending[key] = value
            return this
        }
    }
}
