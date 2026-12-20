package com.justparla.parla.conversation

import org.junit.Assert.assertEquals
import org.junit.Test

class ScrollPlanTest {
    @Test
    fun nothingToDoStaysPut() {
        assertEquals(ScrollAction.None, scrollPlan(follow = false, jumpIndex = null))
    }

    @Test
    fun followingGoesToTheNewest() {
        assertEquals(ScrollAction.Newest, scrollPlan(follow = true, jumpIndex = null))
    }

    @Test
    fun aJumpGoesToItsRow() {
        assertEquals(ScrollAction.ToIndex(7), scrollPlan(follow = false, jumpIndex = 7))
    }

    @Test
    fun aJumpWinsOverFollowingInTheSameUpdate() {
        assertEquals(ScrollAction.ToIndex(3), scrollPlan(follow = true, jumpIndex = 3))
        assertEquals(ScrollAction.ToIndex(0), scrollPlan(follow = true, jumpIndex = 0))
    }

    @Test
    fun aJumpToARowThatIsNotShownDoesNotSuppressFollowing() {
        assertEquals(ScrollAction.Newest, scrollPlan(follow = true, jumpIndex = -1))
        assertEquals(ScrollAction.None, scrollPlan(follow = false, jumpIndex = -1))
    }

    @Test
    fun theJumpDoesNotCarryOverToTheNextUpdate() {
        assertEquals(ScrollAction.ToIndex(3), scrollPlan(follow = true, jumpIndex = 3))
        assertEquals(ScrollAction.Newest, scrollPlan(follow = true, jumpIndex = null))
        assertEquals(ScrollAction.None, scrollPlan(follow = false, jumpIndex = null))
    }
}
