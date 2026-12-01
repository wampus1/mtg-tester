// Goldfish games in Forge for mtg-tester: the deck under test (Forge's AI) against passive
// opponents that never cast, attack or block (they always pass priority and keep their hand).
//
//   java -cp <forge jar>:<classes> GoldfishSim <deck.dck> <opponents> <games> <seed> <timeout s> <user dir>
//
// Run from Forge's forge-gui directory (it reads res/). Compared with `forge sim` it loads Forge
// once with card scripts read lazily, skips the AI for the passive opponents, seeds each game on
// its own (game i uses seed + i, so a game can be replayed alone), and prints a snapshot of the
// deck's board at the end of each of its turns. Output per game: Forge's game log, then "SNAP"
// lines, then Forge's usual "Game Result:" line.
import com.google.common.eventbus.Subscribe;
import forge.GuiDesktop;
import forge.LobbyPlayer;
import forge.ai.LobbyPlayerAi;
import forge.ai.PlayerControllerAi;
import forge.deck.Deck;
import forge.deck.io.DeckSerializer;
import forge.game.Game;
import forge.game.GameEndReason;
import forge.game.GameLogEntry;
import forge.game.GameLogEntryType;
import forge.game.GameRules;
import forge.game.GameType;
import forge.game.Match;
import forge.game.card.Card;
import forge.game.combat.Combat;
import forge.game.event.GameEventTurnBegan;
import forge.game.player.Player;
import forge.game.player.RegisteredPlayer;
import forge.game.spellability.SpellAbility;
import forge.game.zone.ZoneType;
import forge.gui.GuiBase;
import forge.model.FModel;
import forge.player.GamePlayerUtil;
import forge.util.MyRandom;
import forge.view.TimeLimitedCodeBlock;

import java.io.File;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumSet;
import java.util.List;
import java.util.Random;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

public class GoldfishSim {
    /** A player that always passes, never attacks or blocks, and keeps its opening hand. */
    static class PassiveController extends PlayerControllerAi {
        PassiveController(Game g, Player p, LobbyPlayer lp) {
            super(g, p, lp);
        }

        @Override
        public List<SpellAbility> chooseSpellAbilityToPlay() {
            return null;
        }

        @Override
        public void declareAttackers(Player attacker, Combat combat) {}

        @Override
        public void declareBlockers(Player defender, Combat combat) {}

        @Override
        public boolean mulliganKeepHand(Player firstPlayer, int cardsToReturn) {
            return true;
        }
    }

    static class PassiveLobby extends LobbyPlayerAi {
        PassiveLobby(String name) {
            super(name, null);
        }

        @Override
        public Player createIngamePlayer(Game game, final int id) {
            Player p = new Player(getName(), game, id);
            p.setFirstController(new PassiveController(game, p, this));
            return p;
        }
    }

    /** Board snapshots of the deck under test at the end of each of its turns. */
    static class Snapshots {
        final Player me;
        final List<String> lines = new ArrayList<>();
        int myTurns = 0;
        boolean inMyTurn = false;

        Snapshots(Player me) {
            this.me = me;
        }

        void snap() {
            int lands = 0, creatures = 0, power = 0, artifacts = 0, mana = 0;
            for (Card c : me.getCardsIn(ZoneType.Battlefield)) {
                if (c.isLand()) lands++;
                if (!c.getManaAbilities().isEmpty()) mana++;
                if (c.isArtifact()) artifacts++;
                if (c.isCreature()) {
                    creatures++;
                    power += Math.max(0, c.getNetPower());
                }
            }
            lines.add(String.format("SNAP: %d lands=%d mana=%d hand=%d creatures=%d power=%d artifacts=%d",
                    myTurns, lands, mana, me.getCardsIn(ZoneType.Hand).size(), creatures, power, artifacts));
        }

        String commandZone = null;

        @Subscribe
        public void onTurn(GameEventTurnBegan e) {
            if (commandZone == null) {
                // Each passive opponent gets one harmless creature (an Ornithopter, 0/2; they never
                // attack or block). Forge's AI won't cast a creature whose enter trigger has no
                // target it would want (Lagrella, Man-o'-War...), so with no opposing creatures
                // those cards would never be cast in a goldfish.
                Game game = me.getGame();
                forge.item.PaperCard pc = FModel.getMagicDb().getCommonCards().getCard("Ornithopter");
                if (pc != null) {
                    for (Player p : game.getPlayers()) {
                        if (p.getId() == me.getId()) continue;
                        Card c = Card.fromPaperCard(pc, p);
                        game.getAction().moveTo(ZoneType.Battlefield, c, null, null);
                    }
                }
                StringBuilder b = new StringBuilder();
                for (Card c : me.getCardsIn(ZoneType.Command)) {
                    b.append(b.length() == 0 ? "" : "; ").append(c.getName());
                }
                commandZone = b.toString();
            }
            if (inMyTurn) snap();
            inMyTurn = e.turnOwner() != null && e.turnOwner().getId() == me.getId();
            if (inMyTurn) myTurns++;
        }
    }

    public static void main(String[] args) throws Exception {
        String deckPath = args[0];
        int opponents = Integer.parseInt(args[1]);
        int games = Integer.parseInt(args[2]);
        long seed = Long.parseLong(args[3]);
        int timeout = Integer.parseInt(args[4]);
        String userDir = args[5];
        // Starting life for every player (Pauper EDH: 30); Forge's Commander default otherwise.
        int life = args.length > 6 ? Integer.parseInt(args[6]) : 0;
        // Our own Forge user directory: card scripts read lazily, nothing written to ~/.forge.
        File prefs = new File(userDir, "preferences");
        prefs.mkdirs();
        Files.writeString(new File(prefs, "forge.preferences").toPath(), "LOAD_CARD_SCRIPTS_LAZILY=true\n");
        String ud = new File(userDir).getAbsolutePath() + File.separator;
        // Forge reads its user and cache directories from forge.profile.properties here.
        Files.writeString(new File("forge.profile.properties").toPath(),
                "userDir=" + ud + "\ncacheDir=" + ud + "cache" + File.separator + "\n");
        System.setProperty("java.awt.headless", "true");
        GuiBase.setInterface(new GuiDesktop());
        FModel.initialize(null, null);

        Deck deck = DeckSerializer.fromFile(new File(deckPath));
        if (deck == null) {
            System.out.println("Could not load deck " + deckPath);
            System.exit(2);
        }
        GameRules rules = new GameRules(GameType.Commander);
        rules.setAppliedVariants(EnumSet.of(GameType.Commander));
        rules.setGamesPerMatch(1);
        List<RegisteredPlayer> players = new ArrayList<>();
        RegisteredPlayer rp = RegisteredPlayer.forCommander(deck);
        if (life > 0) rp.setStartingLife(life);
        rp.setPlayer(GamePlayerUtil.createAiPlayer("Ai(1)-" + deck.getName(), 0));
        players.add(rp);
        Deck dummy = DeckSerializer.fromFile(new File(new File(deckPath).getParentFile(), "dummy.dck"));
        for (int i = 0; i < opponents; i++) {
            RegisteredPlayer d = RegisteredPlayer.forCommander(dummy);
            if (life > 0) d.setStartingLife(life);
            d.setPlayer(new PassiveLobby("Ai(" + (i + 2) + ")-Dummy" + i));
            players.add(d);
        }
        for (int i = 0; i < games; i++) {
            MyRandom.setRandom(new Random(seed + i));
            Match mc = new Match(rules, players, "Goldfish");
            final Game g = mc.createGame();
            g.setNoGUIUser();
            Player me = g.getPlayers().get(0);
            Snapshots snaps = new Snapshots(me);
            g.subscribeToEvents(snaps);
            long t0 = System.currentTimeMillis();
            boolean draw = false;
            try {
                TimeLimitedCodeBlock.runWithTimeout(() -> mc.startGame(g), timeout, TimeUnit.SECONDS);
            } catch (TimeoutException e) {
                draw = true;
            } catch (Exception | StackOverflowError e) {
                e.printStackTrace();
                draw = true;
            } finally {
                g.setGameOver(GameEndReason.Draw);
            }
            if (snaps.inMyTurn) snaps.snap();
            List<GameLogEntry> log = g.getGameLog().getLogEntries(null);
            Collections.reverse(log);
            StringBuilder sb = new StringBuilder();
            for (GameLogEntry l : log) {
                sb.append(l).append('\n');
            }
            sb.append("CMDZONE: ").append(snaps.commandZone == null ? "" : snaps.commandZone).append('\n');
            for (String s : snaps.lines) {
                sb.append(s).append('\n');
            }
            long ms = System.currentTimeMillis() - t0;
            if (draw || g.getOutcome() == null || g.getOutcome().isDraw()) {
                sb.append(String.format("%nGame Result: Game %d ended in a Draw! Took %d ms.%n", i + 1, ms));
            } else {
                sb.append(String.format("%nGame Result: Game %d ended in %d ms. %s has won!%n", i + 1, ms,
                        g.getOutcome().getWinningLobbyPlayer().getName()));
            }
            System.out.print(sb);
            System.out.flush();
        }
        System.exit(0);
    }
}
