//! 1.8-style melee: no attack cooldown, knockback suited to void fights.

use crate::catalog::ArmorTier;
use crate::player::{Combatant, MAX_HEALTH};
use crate::upgrades::TeamUpgrades;

/// Vanilla 1.9+ base attack speed is 4. 1024 removes the cooldown bar.
pub const ATTACK_SPEED_18: f64 = 1024.0;

/// Ticks between bot/human swings in this sim (about 0.5s).
pub const SWING_COOLDOWN_TICKS: u32 = 10;

pub fn melee_damage(attacker: &Combatant, upgrades: &TeamUpgrades) -> f32 {
    let mut dmg = attacker.inv.best_melee_damage();
    if upgrades.sharpness {
        dmg += 1.25;
    }
    dmg
}

pub fn armor_reduction(victim: &Combatant, protection: u8) -> f32 {
    let base = match victim.inv.armor {
        ArmorTier::Leather => 0.08,
        ArmorTier::Chainmail => 0.16,
        ArmorTier::Iron => 0.24,
        ArmorTier::Diamond => 0.32,
    };
    (base + 0.04 * f32::from(protection)).min(0.80)
}

/// Apply a melee hit. Returns damage dealt, or 0 if friendly / not alive.
pub fn melee_hit(
    attacker: &mut Combatant,
    victim: &mut Combatant,
    atk_up: &TeamUpgrades,
    def_up: &TeamUpgrades,
) -> f32 {
    if !attacker.is_alive() || !victim.is_alive() || attacker.team == victim.team {
        return 0.0;
    }
    if attacker.attack_cooldown > 0 {
        return 0.0;
    }
    attacker.swinging = true;
    attacker.attack_cooldown = SWING_COOLDOWN_TICKS;
    victim.invis = 0;
    let raw = melee_damage(attacker, atk_up);
    let reduced = raw * (1.0 - armor_reduction(victim, def_up.protection));
    let kb = if attacker.inv.knockback_stick > 0 {
        1.6
    } else {
        0.6
    };
    let dx = victim.x - attacker.x;
    let dz = victim.z - attacker.z;
    let dist = dx.hypot(dz).max(0.001);
    victim.vx += dx / dist * kb;
    victim.vz += dz / dist * kb;
    victim.vy += 0.36;
    victim.health = (victim.health - reduced).max(0.0);
    reduced
}

pub fn bow_hit(attacker: &mut Combatant, victim: &mut Combatant, charged: bool) -> f32 {
    if !attacker.is_alive() || !victim.is_alive() || attacker.team == victim.team {
        return 0.0;
    }
    if attacker.inv.arrows == 0
        && attacker.inv.bow == 0
        && attacker.inv.power_bow == 0
        && attacker.inv.punch_bow == 0
    {
        return 0.0;
    }
    attacker.inv.arrows = attacker.inv.arrows.saturating_sub(1);
    let mut dmg = if charged { 9.0 } else { 5.0 };
    if attacker.inv.power_bow > 0 || attacker.inv.punch_bow > 0 {
        dmg += 1.25;
    }
    if attacker.inv.punch_bow > 0 {
        let dx = victim.x - attacker.x;
        let dz = victim.z - attacker.z;
        let dist = dx.hypot(dz).max(0.001);
        victim.vx += dx / dist * 1.4;
        victim.vz += dz / dist * 1.4;
        victim.vy += 0.4;
    }
    victim.health = (victim.health - dmg).max(0.0);
    victim.invis = 0;
    dmg
}

pub fn fireball_knockback(attacker: &Combatant, victim: &mut Combatant) {
    if attacker.team == victim.team && attacker.id != victim.id {
        let dx = victim.x - attacker.x;
        let dz = victim.z - attacker.z;
        let dist = dx.hypot(dz).max(0.001);
        victim.vx += dx / dist * 1.8;
        victim.vz += dz / dist * 1.8;
        victim.vy += 0.55;
        return;
    }
    if attacker.id == victim.id {
        let yaw = f64::from(attacker.yaw).to_radians();
        victim.vx -= yaw.sin() * 1.6;
        victim.vz += yaw.cos() * 1.6;
        victim.vy += 0.7;
        return;
    }
    let dx = victim.x - attacker.x;
    let dz = victim.z - attacker.z;
    let dist = dx.hypot(dz).max(0.001);
    victim.vx += dx / dist * 1.5;
    victim.vz += dz / dist * 1.5;
    victim.vy += 0.5;
}

pub fn heal_tick(player: &mut Combatant, heal_pool: bool, at_base: bool) {
    if !player.is_alive() {
        return;
    }
    if heal_pool && at_base {
        player.health = (player.health + 0.15).min(MAX_HEALTH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ShopItem;
    use crate::config::BotDifficulty;
    use crate::player::BotRole;
    use crate::team::TeamColor;

    fn dude(team: TeamColor, name: &str) -> Combatant {
        Combatant::new(
            name,
            team,
            true,
            BotRole::Bridger,
            BotDifficulty::Normal,
            (0.0, 70.0, 0.0),
        )
    }

    #[test]
    fn friendly_fire_blocked() {
        let mut a = dude(TeamColor::Red, "a");
        let mut b = dude(TeamColor::Red, "b");
        b.x = 1.0;
        assert_eq!(
            melee_hit(
                &mut a,
                &mut b,
                &TeamUpgrades::default(),
                &TeamUpgrades::default()
            ),
            0.0
        );
    }

    #[test]
    fn sharpness_and_diamond_hurt_more() {
        let mut a = dude(TeamColor::Red, "a");
        a.inv.add_shop_item(ShopItem::DiamondSword, TeamColor::Red);
        let mut b = dude(TeamColor::Blue, "b");
        b.x = 1.0;
        let mut up = TeamUpgrades::default();
        up.sharpness = true;
        let dmg = melee_hit(&mut a, &mut b, &up, &TeamUpgrades::default());
        assert!(dmg > 7.0);
        assert!(b.health < MAX_HEALTH);
        assert!(b.vx.abs() > 0.0 || b.vz.abs() > 0.0);
    }

    #[test]
    fn swing_cooldown_blocks_a_second_hit() {
        let mut a = dude(TeamColor::Red, "a");
        let mut b = dude(TeamColor::Blue, "b");
        b.x = 1.0;
        let d1 = melee_hit(
            &mut a,
            &mut b,
            &TeamUpgrades::default(),
            &TeamUpgrades::default(),
        );
        assert!(d1 > 0.0);
        let hp = b.health;
        let d2 = melee_hit(
            &mut a,
            &mut b,
            &TeamUpgrades::default(),
            &TeamUpgrades::default(),
        );
        assert_eq!(d2, 0.0);
        assert_eq!(b.health, hp);
        a.attack_cooldown = 0;
        let d3 = melee_hit(
            &mut a,
            &mut b,
            &TeamUpgrades::default(),
            &TeamUpgrades::default(),
        );
        assert!(d3 > 0.0);
        assert!(b.health < hp);
    }
}
