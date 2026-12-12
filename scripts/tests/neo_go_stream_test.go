// Run inside the NeoGo v0.123.0 rpcsrv test package as described in
// docs/guides/websocket.md. Only the node's in-memory unit test chain is used.
package rpcsrv

import (
	"bytes"
	"context"
	"encoding/hex"
	"encoding/json"
	"math/big"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/nspcc-dev/neo-go/internal/testchain"
	"github.com/nspcc-dev/neo-go/pkg/config"
	"github.com/nspcc-dev/neo-go/pkg/config/netmode"
	"github.com/nspcc-dev/neo-go/pkg/core"
	"github.com/nspcc-dev/neo-go/pkg/core/native"
	"github.com/nspcc-dev/neo-go/pkg/core/native/nativehashes"
	"github.com/nspcc-dev/neo-go/pkg/core/state"
	"github.com/nspcc-dev/neo-go/pkg/neotest"
	testnet "github.com/nspcc-dev/neo-go/pkg/neotest/chain"
	"github.com/nspcc-dev/neo-go/pkg/smartcontract/trigger"
	"github.com/nspcc-dev/neo-go/pkg/util"
	"github.com/nspcc-dev/neo-go/pkg/vm/stackitem"
	"github.com/stretchr/testify/require"
	"go.uber.org/zap/zaptest"
)

// Deploy the pinned NeoNS bytecode to a fresh chain. Only this test fixture
// executes transactions, always using the local validator and test accounts.
func TestRustSdkNeoNS(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	raw, err := os.ReadFile(os.Getenv("SDK_TEST_NNS"))
	require.NoError(t, err)
	var deployed state.Contract
	require.NoError(t, json.Unmarshal(raw, &deployed))
	require.EqualValues(t, 3476526683, deployed.NEF.CalculateChecksum())
	bc, validator := testnet.NewSingle(t)
	e := neotest.NewExecutor(t, bc, validator, validator)
	local := &neotest.Contract{
		Hash: state.CreateContractHash(validator.ScriptHash(), deployed.NEF.Checksum, deployed.Manifest.Name),
		NEF:  &deployed.NEF, Manifest: &deployed.Manifest,
	}
	e.DeployContract(t, local, nil)
	cfg, err := config.Load("../../../config", netmode.UnitTestNet)
	require.NoError(t, err)
	_, rpc, server := wrapUnitTestChain(t, bc, nil, cfg, zaptest.NewLogger(t))
	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	defer cancel()
	base := []string{"--config", filepath.Join(t.TempDir(), "config.toml"), "--network", server.URL,
		"--format", "json", "contract", "nns", "--resolver", local.Hash.StringLE()}
	run := func(args ...string) map[string]any {
		out, err := exec.CommandContext(ctx, cli, append(base, args...)...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		var data map[string]any
		require.NoError(t, json.Unmarshal(out, &data))
		rpc.sessionsLock.Lock()
		open := len(rpc.sessions)
		rpc.sessionsLock.Unlock()
		require.Zero(t, open)
		return data
	}
	const name = "rustsdk.neo"
	require.Equal(t, true, run("quote", name)["available"])
	require.Equal(t, true, run("quote", "a.neo")["requires_committee"])
	owner := validator.ScriptHash().StringLE()
	admin := e.NewAccount(t)
	account := admin.ScriptHash().StringLE()
	preview := func(signers []neotest.Signer, operation ...string) (map[string]any, []byte) {
		args := []string{"preview"}
		for _, signer := range signers {
			args = append(args, "--account", signer.ScriptHash().StringLE())
		}
		data := run(append(args, operation...)...)
		require.Equal(t, true, data["simulated"])
		require.Equal(t, "0x"+local.Hash.StringLE(), data["resolver"])
		gas, err := strconv.ParseFloat(data["gas_consumed"].(string), 64)
		require.NoError(t, err)
		require.Positive(t, gas)
		script, err := hex.DecodeString(data["script_hex"].(string))
		require.NoError(t, err)
		return data, script
	}
	rejected := func(signer string, reason string, operation ...string) {
		args := append([]string{"preview", "--account", signer}, operation...)
		cmd := exec.CommandContext(ctx, cli, append(base, args...)...)
		var stderr bytes.Buffer
		cmd.Stderr = &stderr
		out, err := cmd.Output()
		require.Error(t, err)
		require.NoError(t, ctx.Err())
		require.Empty(t, out)
		require.Contains(t, stderr.String(), reason)
	}
	byOwner := []neotest.Signer{validator}
	_, script := preview(byOwner, "register", name, "--owner", owner)
	require.Equal(t, true, run("quote", name)["available"])
	e.InvokeScriptCheckHALT(t, script, byOwner, stackitem.NewBool(true))
	require.Equal(t, false, run("quote", name)["available"])
	rejected(owner, "is not available", "register", name, "--owner", owner)
	info := run("registration", name)
	require.Equal(t, "0x"+owner, info["owner"])
	require.Nil(t, info["admin"])
	old := int64(info["expiration"].(float64))
	renew, script := preview(byOwner, "renew", name, "--years", "2")
	newExpiration := int64(renew["expiration"].(float64))
	require.Greater(t, newExpiration, old)
	e.InvokeScriptCheckHALT(t, script, byOwner, stackitem.Make(newExpiration))
	require.EqualValues(t, newExpiration, run("registration", name)["expiration"])
	rejected(owner, "Invocation failed", "renew", name, "--years", "10")

	rejected(owner, "Invocation failed", "set-admin", name, "--admin", account)
	both := []neotest.Signer{validator, admin}
	_, script = preview(both, "set-admin", name, "--admin", account)
	e.InvokeScriptCheckHALT(t, script, both)
	require.Equal(t, "0x"+account, run("registration", name)["admin"])

	byAdmin := []neotest.Signer{admin}
	sub := "docs." + name
	_, script = preview(byAdmin, "set-record", sub, "--type", "TXT", "--data", "hello")
	e.InvokeScriptCheckHALT(t, script, byAdmin)
	require.Equal(t, "hello", run("resolve", sub, "--direct")["data"])
	_, script = preview(byOwner, "clear-admin", name)
	e.InvokeScriptCheckHALT(t, script, byOwner)
	require.Nil(t, run("registration", name)["admin"])
	rejected(account, "Invocation failed", "delete-record", sub, "--type", "TXT")
	_, script = preview(byOwner, "delete-record", sub, "--type", "TXT")
	e.InvokeScriptCheckHALT(t, script, byOwner)
	require.Nil(t, run("resolve", sub, "--direct")["data"])
	_, script = preview(byOwner, "add-root", "sdk")
	e.InvokeScriptCheckHALT(t, script, byOwner)
	require.Equal(t, true, run("quote", "rustsdk.sdk")["available"])
	rejected(account, "Invocation failed", "set-price", "--prices", "1")
	_, script = preview(byOwner, "set-price", "--prices", "1.00000001,restricted,0,0.00000001")
	e.InvokeScriptCheckHALT(t, script, byOwner)
	require.Equal(t, "100000001", run("quote", "rustsdk.sdk")["annual_base_units"])
	require.Equal(t, true, run("quote", "a.sdk")["requires_committee"])
	require.Equal(t, "0", run("quote", "ab.sdk")["annual_base_units"])
	require.Equal(t, "1", run("quote", "abc.sdk")["annual_base_units"])
}

func TestRustSdkNativeStream(t *testing.T) {
	t.Run("default", func(t *testing.T) { checkRustStream(t, false) })
	t.Run("save-invocations", func(t *testing.T) { checkRustStream(t, true) })
}

func checkRustStream(t *testing.T, saveCalls bool) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli, "set SDK_TEST_CLI to the absolute path of neo-cli")
	var chain *core.Blockchain
	var rpc *Server
	var server *httptest.Server
	if saveCalls {
		chain, rpc, server = initClearServerWithCustomConfig(t, func(cfg *config.Config) {
			cfg.ApplicationConfiguration.SaveInvocations = true
		})
	} else {
		chain, rpc, server = initClearServerWithInMemoryChain(t)
	}
	url := "ws" + strings.TrimPrefix(server.URL, "http") + "/ws"
	blocks := getTestBlocks(t)[:8]
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Minute)
	defer cancel()

	const gas = "0xd2a4cff31913016155e38e474a2c06d08be276cf"
	var all, filtered, errorsAll, errorsFiltered, hooks, errorsHooks bytes.Buffer
	// A short fixed duration lets an early client disconnect before the
	// last process has started. Stop at the pinned eight-block fixture's
	// event counts instead. Keep a deadline for missing events.
	notifications, gasTransfers := 46, 30
	if saveCalls {
		notifications, gasTransfers = 35, 26
	}
	events := notifications
	for _, b := range blocks {
		// One block, two persistence hooks, one transaction and execution per transaction.
		events += 3 + 2*len(b.Transactions)
	}
	start := func(stdout, stderr *bytes.Buffer, count int, feeds ...string) *exec.Cmd {
		args := []string{"blockchain", "subscribe", "--url", url, "--count", strconv.Itoa(count), "--duration", "60"}
		cmd := exec.CommandContext(ctx, cli, append(args, feeds...)...)
		cmd.Stdout, cmd.Stderr = stdout, stderr
		require.NoError(t, cmd.Start())
		return cmd
	}
	stream := start(&all, &errorsAll, events, "--events", "block,transaction,notification,execution")
	transfers := start(&filtered, &errorsFiltered, gasTransfers, "--contract", gas, "--event", "Transfer")
	firstHash := "0x" + blocks[0].Hash().StringLE()
	firstHooks := start(&hooks, &errorsHooks, 2, "--state", "HALT", "--container", firstHash)
	// Wait for all clients to subscribe before submitting any local fixture.
	subscribed := func() bool {
		rpc.subsCounterLock.RLock()
		defer rpc.subsCounterLock.RUnlock()
		return rpc.blockSubs == 1 && rpc.transactionSubs == 1 && rpc.notificationSubs == 2 && rpc.executionSubs == 2
	}
	require.Eventually(t, subscribed, 40*time.Second, 10*time.Millisecond)
	type position struct{ Container, Trigger string }
	var positions []position
	var ids []string
	for _, b := range blocks {
		blockID := "0x" + b.Hash().StringLE()
		positions = append(positions, position{blockID, "OnPersist"})
		for _, tx := range b.Transactions {
			positions = append(positions, position{"0x" + tx.Hash().StringLE(), "Application"})
			ids = append(ids, "0x"+tx.Hash().StringLE())
		}
		positions = append(positions, position{blockID, "PostPersist"})
		require.NoError(t, chain.AddBlock(b))
	}
	err := stream.Wait()
	require.NoError(t, err, errorsAll.String())
	err = transfers.Wait()
	require.NoError(t, err, errorsFiltered.String())
	err = firstHooks.Wait()
	require.NoError(t, err, errorsHooks.String())

	type notification struct {
		Container, Contract, EventName string
		State                          any
	}
	type execution struct {
		Trigger, VMState, GasConsumed string
		Invocations                   []json.RawMessage
		Stack                         json.RawMessage
		Exception                     *string
		Notifications                 []notification
	}
	type event struct {
		Execution                       *execution
		Type, Hash, Container, Contract string
		Name                            string `json:"event_name"`
		Index                           uint32
		Transactions                    []string
		State                           json.RawMessage
	}
	decode := func(buf *bytes.Buffer) []event {
		lines := bytes.Split(bytes.TrimSpace(buf.Bytes()), []byte{'\n'})
		events := make([]event, len(lines))
		for i, line := range lines {
			require.NoError(t, json.Unmarshal(line, &events[i]))
		}
		return events
	}
	first := decode(&hooks)
	require.Len(t, first, 2)
	for i, trigger := range []string{"OnPersist", "PostPersist"} {
		require.Equal(t, "execution", first[i].Type)
		require.Equal(t, firstHash, first[i].Container)
		require.NotNil(t, first[i].Execution)
		require.Equal(t, "HALT", first[i].Execution.VMState)
		require.Equal(t, trigger, first[i].Execution.Trigger)
	}
	var blockCount, notificationCount int
	var received []string
	var expected []event
	type record struct {
		Container      string
		ExecutionIndex int `json:"execution_index"`
		Execution      *execution
	}
	var live []record
	var executions []position
	byTransaction := make(map[string][]json.RawMessage)
	var replay []map[string][]notification
	for _, row := range decode(&all) {
		switch row.Type {
		case "block":
			require.Less(t, blockCount, len(blocks))
			b := blocks[blockCount]
			require.Equal(t, b.Index, row.Index)
			require.Equal(t, "0x"+b.Hash().StringLE(), row.Hash)
			require.Len(t, row.Transactions, len(b.Transactions))
			for i, tx := range b.Transactions {
				require.Equal(t, "0x"+tx.Hash().StringLE(), row.Transactions[i])
			}
			blockCount++
		case "transaction":
			received = append(received, row.Hash)
		case "execution":
			exec := row.Execution
			require.NotNil(t, exec)
			require.NotEmpty(t, exec.GasConsumed)
			require.Contains(t, []string{"HALT", "FAULT"}, exec.VMState)
			if exec.Trigger == "Application" {
				byTransaction[row.Container] = exec.Invocations
			}
			index := 0
			if exec.Trigger == "PostPersist" {
				index = 1
			}
			live = append(live, record{row.Container, index, exec})
			executions = append(executions, position{row.Container, exec.Trigger})
			if exec.Trigger == "OnPersist" {
				replay = append(replay, map[string][]notification{})
			}
			if exec.VMState == "HALT" {
				group := strings.ToLower(exec.Trigger)
				for _, n := range exec.Notifications {
					n.Container = row.Container
					current := replay[len(replay)-1]
					current[group] = append(current[group], n)
				}
			}
		case "notification":
			require.Len(t, row.Container, 66)
			require.Len(t, row.Contract, 42)
			require.NotEmpty(t, row.Name)
			require.NotEmpty(t, row.State)
			notificationCount++
			if row.Contract == gas && row.Name == "Transfer" {
				expected = append(expected, row)
			}
		default:
			t.Fatalf("unexpected event type %q", row.Type)
		}
	}
	require.Equal(t, len(blocks), blockCount)
	require.Equal(t, ids, received)
	require.Equal(t, notifications, notificationCount)
	require.Len(t, expected, gasTransfers)
	require.Equal(t, expected, decode(&filtered))
	require.Equal(t, positions, executions)
	require.Len(t, replay, len(blocks))
	configFile := filepath.Join(t.TempDir(), "config.toml")
	status, err := exec.CommandContext(ctx, cli, "--config", configFile, "--network", server.URL, "--format", "json", "blockchain", "status").CombinedOutput()
	require.NoError(t, err, "%s", status)
	var summary struct {
		Application struct {
			SaveInvocations *bool `json:"save_invocations"`
		}
		BlockCount uint32 `json:"block_count"`
	}
	require.NoError(t, json.Unmarshal(status, &summary), "%s", status)
	require.Equal(t, blocks[len(blocks)-1].Index+1, summary.BlockCount)
	if saveCalls {
		require.NotNil(t, summary.Application.SaveInvocations)
		require.True(t, *summary.Application.SaveInvocations)
	} else {
		require.Nil(t, summary.Application.SaveInvocations)
	}
	invocationCount := 0
	checkInvocations := func(want, got []json.RawMessage, source string) {
		require.Len(t, got, len(want), source)
		for i := range want {
			require.JSONEq(t, string(want[i]), string(got[i]), source)
		}
	}
	checkedTx := false
	var historical []record
	for i, b := range blocks {
		for _, tx := range b.Transactions {
			results, err := chain.GetAppExecResults(tx.Hash(), trigger.Application)
			require.NoError(t, err)
			require.Len(t, results, 1)
			reference, err := json.Marshal(results[0].Invocations)
			require.NoError(t, err)
			var calls []json.RawMessage
			require.NoError(t, json.Unmarshal(reference, &calls))
			invocationCount += len(calls)
			id := "0x" + tx.Hash().StringLE()
			if !checkedTx {
				txOutput, txErr := exec.CommandContext(ctx, cli, "--config", configFile, "--network", server.URL, "--format", "json", "blockchain", "show-tx", "--hash", id).CombinedOutput()
				require.NoError(t, txErr, "%s", txOutput)
				var parsed struct{ Hash string }
				require.NoError(t, json.Unmarshal(txOutput, &parsed), "%s", txOutput)
				require.Equal(t, id, parsed.Hash)
				checkedTx = true
			}
			checkInvocations(calls, byTransaction[id], "WebSocket execution "+id)
			out, err := exec.CommandContext(ctx, cli, "--config", configFile, "--network", server.URL, "blockchain", "app-log", "--hash", id).CombinedOutput()
			require.NoError(t, err, "%s", out)
			var log struct{ Executions []execution }
			require.NoError(t, json.Unmarshal(out, &log))
			require.Len(t, log.Executions, 1)
			checkInvocations(calls, log.Executions[0].Invocations, "application log "+id)
		}
		out, err := exec.CommandContext(ctx, cli, "--config", configFile, "--network", server.URL, "--format", "json", "blockchain", "executions", "--identifier", strconv.FormatUint(uint64(b.Index), 10)).CombinedOutput()
		require.NoError(t, err, "%s", out)
		var records []record
		require.NoError(t, json.Unmarshal(out, &records), "%s", out)
		historical = append(historical, records...)
		for _, portable := range []bool{false, true} {
			args := []string{"--config", configFile, "--network", server.URL, "blockchain", "block-notifications", "--identifier"}
			if portable {
				args = append(args, "0x"+b.Hash().StringLE(), "--from-logs")
			} else {
				args = append(args, strconv.FormatUint(uint64(b.Index), 10))
			}
			out, err := exec.CommandContext(ctx, cli, args...).CombinedOutput()
			require.NoError(t, err, "%s", out)
			var groups map[string][]notification
			require.NoError(t, json.Unmarshal(out, &groups), "%s", out)
			require.Equal(t, replay[i], groups, "block %d from logs %v", b.Index, portable)
		}
	}
	require.Equal(t, live, historical, "execution replay must match each live execution in order")
	if saveCalls {
		require.Positive(t, invocationCount)
	} else {
		require.Zero(t, invocationCount)
	}
	rpc.subsCounterLock.RLock()
	remaining := rpc.blockSubs + rpc.transactionSubs + rpc.notificationSubs + rpc.executionSubs
	rpc.subsCounterLock.RUnlock()
	require.Zero(t, remaining, "all feeds must be closed")
	t.Logf("%d contract invocations matched live and historical results", invocationCount)
	t.Logf("%d blocks, %d transactions, %d executions, %d notifications, %d GAS transfers, both history paths verified", blockCount, len(ids), len(executions), notificationCount, len(expected))
}

// Simulate deposits through the CLI, then have the test chain execute the
// same bytes with its own test signer. Neither CLI command sends a transaction.
func TestRustSdkNotary(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	bc, validator := testnet.NewSingleWithCustomConfig(t, func(cfg *config.Blockchain) {
		cfg.Hardforks = map[string]uint32{config.HFFaun.String(): 0}
	})
	cfg, err := config.Load("../../../config", netmode.UnitTestNet)
	require.NoError(t, err)
	_, rpc, server := wrapUnitTestChain(t, bc, nil, cfg, zaptest.NewLogger(t))
	e := neotest.NewExecutor(t, bc, validator, validator)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	configFile := filepath.Join(t.TempDir(), "config.toml")
	run := func(args ...string) map[string]any {
		base := []string{"--config", configFile, "--network", server.URL, "--format", "json", "contract"}
		out, err := exec.CommandContext(ctx, cli, append(base, args...)...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		var data map[string]any
		require.NoError(t, json.Unmarshal(out, &data))
		rpc.sessionsLock.Lock()
		open := len(rpc.sessions)
		rpc.sessionsLock.Unlock()
		require.Zero(t, open)
		return data
	}
	payer := validator.ScriptHash().StringLE()
	read := func(owner string) map[string]any {
		deposit := run("notary", "--account", owner)
		require.EqualValues(t, bc.BlockHeight(), deposit["block_height"])
		require.Equal(t, "0x"+owner, deposit["account"])
		return deposit
	}
	apply := func(preview map[string]any) {
		require.Equal(t, true, preview["simulated"])
		script, err := hex.DecodeString(preview["script_hex"].(string))
		require.NoError(t, err)
		e.InvokeScriptCheckHALT(t, script, []neotest.Signer{validator}, stackitem.NewBool(true))
	}
	empty := read(payer)
	require.Equal(t, false, empty["exists"])
	require.Equal(t, false, empty["unlocked"])
	require.Equal(t, "0.2", empty["minimum_gas"])
	require.EqualValues(t, 140, empty["max_not_valid_before_delta"])
	self := run("preview-notary-deposit", "--account", payer, "--amount", "0.20000001", "--till", "5")
	require.EqualValues(t, 5, self["estimated_till"])
	require.Equal(t, empty, read(payer))
	apply(self)
	locked := read(payer)
	require.Equal(t, "20000001", locked["base_units"])
	require.Equal(t, "0", locked["minimum_gas"])
	require.EqualValues(t, 5, locked["minimum_till"])
	require.Equal(t, false, locked["unlocked"])
	topUp := run("preview-notary-deposit", "--account", payer, "--amount", "0.00000001", "--till", "6")
	apply(topUp)
	require.Equal(t, "0.20000002", read(payer)["gas"])
	require.EqualValues(t, 6, read(payer)["till"])

	// The first payment for another account uses the default lock. A
	// subsequent third-party payment cannot extend the owner's lock.
	e.CommitteeInvoker(nativehashes.PolicyContract).Invoke(t, stackitem.Null{}, "setAttributeFee", 0x22, 12345)
	other := util.Uint160{1, 2, 3}.StringLE()
	require.Equal(t, "24690", read(other)["minimum_base_units"])
	first := run("preview-notary-deposit", "--account", payer, "--beneficiary", other, "--amount", "0.00024690", "--till", "55")
	want := bc.BlockHeight() + 5760
	require.EqualValues(t, want, first["estimated_till"])
	apply(first)
	require.EqualValues(t, want, read(other)["till"])
	again := run("preview-notary-deposit", "--account", payer, "--beneficiary", other, "--amount", "0.00000001", "--till", "6000")
	require.EqualValues(t, want, again["estimated_till"])
	apply(again)
	third := read(other)
	require.EqualValues(t, want, third["till"])
	require.Equal(t, "24691", third["base_units"])
	require.Equal(t, false, read(payer)["unlocked"])
	e.AddNewBlock(t)
	require.EqualValues(t, 6, bc.BlockHeight())
	require.Equal(t, true, read(payer)["unlocked"])

	// Relock the deposit, wait for the exact expiration block, and send
	// the full amount to a distinct recipient on the disposable chain.
	lock := run("preview-notary-lock", "--account", payer, "--till", "9")
	require.EqualValues(t, 6, read(payer)["till"])
	apply(lock)
	require.EqualValues(t, 9, read(payer)["till"])
	e.AddNewBlock(t)
	require.EqualValues(t, 8, bc.BlockHeight())
	require.Equal(t, false, read(payer)["unlocked"])
	e.AddNewBlock(t)
	require.Equal(t, true, read(payer)["unlocked"])
	defaultTo := run("preview-notary-withdraw", "--account", payer)
	require.Equal(t, "0x"+payer, defaultTo["to"])
	recipient := util.Uint160{4, 5, 6}
	withdraw := run("preview-notary-withdraw", "--account", payer, "--to", recipient.StringLE())
	require.Equal(t, "0x"+recipient.StringLE(), withdraw["to"])
	require.Equal(t, "20000002", withdraw["base_units"])
	require.Equal(t, true, read(payer)["exists"])
	e.CheckGASBalance(t, recipient, big.NewInt(0))
	apply(withdraw)
	e.CheckGASBalance(t, recipient, big.NewInt(20000002))
	require.Equal(t, false, read(payer)["exists"])
	require.Equal(t, "24691", read(other)["base_units"])

	// The designation persists in this block but becomes effective at
	// the next index. The CLI defaults to the latest persisted height.
	pub := testchain.PrivateKey(0).PublicKey()
	e.CommitteeInvoker(nativehashes.RoleManagement).Invoke(t, stackitem.Null{}, "designateAsRole", 32, []any{pub.Bytes()})
	current := run("designated", "--role", "notary")
	require.EqualValues(t, bc.BlockHeight(), current["block_index"])
	require.Empty(t, current["public_keys"])
	next := run("designated", "--role", "notary", "--height", strconv.Itoa(int(bc.BlockHeight()+1)))
	require.Equal(t, []any{pub.StringCompressed()}, next["public_keys"])
	e.AddNewBlock(t)
	require.Equal(t, next, run("designated", "--role", "notary"))
}

// Check getter availability and fee units across Echidna and Faun.
func TestRustSdkPolicy(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	bc, validator := testnet.NewSingleWithCustomConfig(t, func(cfg *config.Blockchain) {
		cfg.Hardforks = map[string]uint32{config.HFEchidna.String(): 2, config.HFFaun.String(): 4}
	})
	cfg, err := config.Load("../../../config", netmode.UnitTestNet)
	require.NoError(t, err)
	_, rpc, server := wrapUnitTestChain(t, bc, nil, cfg, zaptest.NewLogger(t))
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	configFile := filepath.Join(t.TempDir(), "config.toml")
	invoke := func(args ...string) ([]byte, error) {
		base := []string{"--config", configFile, "--network", server.URL, "--format", "json", "contract"}
		out, err := exec.CommandContext(ctx, cli, append(base, args...)...).CombinedOutput()
		rpc.sessionsLock.Lock()
		open := len(rpc.sessions)
		rpc.sessionsLock.Unlock()
		require.Zero(t, open)
		return out, err
	}
	run := func(args ...string) []byte {
		out, err := invoke(args...)
		require.NoError(t, err, "%s", out)
		return out
	}
	read := func() map[string]any {
		var values map[string]any
		require.NoError(t, json.Unmarshal(run("policy"), &values))
		require.EqualValues(t, 1000, values["fee_per_byte"])
		require.EqualValues(t, 100000, values["storage_price"])
		require.Contains(t, values, "temporary_storage_max_ttl")
		require.Nil(t, values["temporary_storage_max_ttl"])
		return values
	}
	before := read()
	require.EqualValues(t, 30, before["exec_fee_factor"])
	require.Contains(t, before, "exec_pico_fee_factor")
	require.Nil(t, before["exec_pico_fee_factor"])

	for _, field := range []string{"milliseconds_per_block", "max_valid_until_block_increment", "max_traceable_blocks"} {
		require.Contains(t, before, field)
		require.Nil(t, before[field])
	}
	e := neotest.NewExecutor(t, bc, validator, validator)
	for bc.BlockHeight() < 2 {
		e.AddNewBlock(t)
	}
	middle := read()
	require.Nil(t, middle["exec_pico_fee_factor"])
	require.Positive(t, middle["milliseconds_per_block"])
	e.AddNewBlock(t)
	// At the last pre-Faun height this pinned node returns an iterator
	// even for the standalone scalar getter. Verify the snapshot rejects
	// it, reports the right field and leaves no session open.
	require.EqualValues(t, 3, bc.BlockHeight())
	var standalone struct {
		Stack []struct{ Type string }
	}
	require.NoError(t, json.Unmarshal(run("call", "--script-hash", nativehashes.PolicyContract.StringLE(), "--method", "getExecFeeFactor"), &standalone))
	require.Len(t, standalone.Stack, 1)
	require.Equal(t, "InteropInterface", standalone.Stack[0].Type)
	out, err := invoke("policy")
	require.Error(t, err)
	require.Contains(t, string(out), "getExecFeeFactor must return an integer")
	e.AddNewBlock(t)
	p := e.CommitteeInvoker(nativehashes.PolicyContract)
	p.Invoke(t, stackitem.Null{}, "setMaxValidUntilBlockIncrement", 230)
	p.Invoke(t, stackitem.Null{}, "setMaxTraceableBlocks", 900)
	p.Invoke(t, stackitem.Null{}, "setMillisecondsPerBlock", 12345)
	after := read()
	require.EqualValues(t, 300000, after["exec_pico_fee_factor"])
	require.EqualValues(t, 12345, after["milliseconds_per_block"])
	require.EqualValues(t, 230, after["max_valid_until_block_increment"])
	require.EqualValues(t, 900, after["max_traceable_blocks"])
	require.JSONEq(t, "[]", string(run("blocked-accounts")))
	require.JSONEq(t, "[]", string(run("whitelist-fees", "--expand")))
	account := util.Uint160{1, 2, 3}
	p.Invoke(t, true, "blockAccount", account)
	p.Invoke(t, stackitem.Null{}, "setWhitelistFeeContract", nativehashes.StdLib, "hexEncode", 1, 0)
	p.Invoke(t, stackitem.Null{}, "setWhitelistFeeContract", nativehashes.StdLib, "hexDecode", 1, 31000)
	for _, mode := range [][]string{{"--batch-size", "1"}, {"--expand"}} {
		var blocked []string
		require.NoError(t, json.Unmarshal(run(append([]string{"blocked-accounts"}, mode...)...), &blocked))
		require.Equal(t, []string{"0x" + account.StringLE()}, blocked)
		type record struct {
			Hash   string `json:"contract_hash"`
			Method string `json:"method"`
			Count  int    `json:"arg_count"`
			Fee    string `json:"fixed_fee"`
		}
		var fees []record
		require.NoError(t, json.Unmarshal(run(append([]string{"whitelist-fees"}, mode...)...), &fees))
		hash := "0x" + nativehashes.StdLib.StringLE()
		require.ElementsMatch(t, []record{{hash, "hexEncode", 1, "0"}, {hash, "hexDecode", 1, "31000"}}, fees)
	}
	p.Invoke(t, stackitem.Null{}, "setExecFeeFactor", 1234)
	updated := read()
	require.EqualValues(t, 0, updated["exec_fee_factor"])
	require.EqualValues(t, 1234, updated["exec_pico_fee_factor"])
}

// Verify the account struct and empty candidate iterator on a populated chain.
func TestRustSdkGovernance(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	_, rpc, server := initServerWithInMemoryChainAndServices(t, false, false, false)
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	configFile := filepath.Join(t.TempDir(), "config.toml")
	run := func(args ...string) []byte {
		base := []string{"--config", configFile, "--network", server.URL, "--format", "json", "contract"}
		out, err := exec.CommandContext(ctx, cli, append(base, args...)...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		return out
	}
	require.JSONEq(t, `{"base_units":"50000000","gas":"0.5"}`, string(run("oracle-price")))
	key := testchain.PrivateKey(0)
	address := run("neo-account", "--account", key.Address())
	hash := run("neo-account", "--account", "0x"+key.PublicKey().GetScriptHash().StringLE())
	require.JSONEq(t, string(address), string(hash))
	require.JSONEq(t, `{"balance":1000,"balance_height":4,"public_key":null,"last_gas_per_vote":"0"}`, string(address))
	require.JSONEq(t, "null", string(run("neo-account", "--account", strings.Repeat("00", 20))))
	require.JSONEq(t, "[]", string(run("candidates")))
	require.JSONEq(t, "[]", string(run("candidates", "--expand")))
	rpc.sessionsLock.Lock()
	open := len(rpc.sessions)
	rpc.sessionsLock.Unlock()
	require.Zero(t, open)

	// Register two candidates on a fresh in-memory chain and cast one vote.
	// Only the Go fixtures change this chain. All CLI calls remain read-only.
	bc, validator, committee := testnet.NewMultiWithCustomConfig(t, func(cfg *config.Blockchain) {
		cfg.Hardforks = map[string]uint32{config.HFFaun.String(): 0}
	})
	cfg, err := config.Load("../../../config", netmode.UnitTestNet)
	require.NoError(t, err)
	_, rpc, server = wrapUnitTestChain(t, bc, nil, cfg, zaptest.NewLogger(t))
	e := neotest.NewExecutor(t, bc, validator, committee)
	neo := e.ValidatorInvoker(nativehashes.NeoToken)
	voter := validator.(neotest.MultiSigner).Single(0)
	// Treasury's verifier checks the committee witness under the verification
	// trigger. No private key or transaction is supplied to the CLI.
	treasury := "0x" + nativehashes.Treasury.StringLE()
	verify := func(signers ...string) bool {
		args := []string{"preview-verify", "--script-hash", treasury}
		for _, signer := range signers {
			args = append(args, "--account", signer)
		}
		var preview struct {
			ScriptHash string `json:"script_hash"`
			Simulated  bool   `json:"simulated"`
			Accepted   *bool  `json:"accepted"`
		}
		require.NoError(t, json.Unmarshal(run(args...), &preview))
		require.Equal(t, treasury, preview.ScriptHash)
		require.True(t, preview.Simulated)
		require.NotNil(t, preview.Accepted)
		return *preview.Accepted
	}
	require.False(t, verify())
	require.False(t, verify(voter.ScriptHash().StringLE()))
	require.True(t, verify(committee.ScriptHash().StringLE()))
	require.True(t, verify(voter.ScriptHash().StringLE(), committee.ScriptHash().StringLE()))
	target := voter.Account().PublicKey()
	other := validator.(neotest.MultiSigner).Single(1)
	for _, signer := range []neotest.SingleSigner{voter, other} {
		neo.WithSigners(validator, signer).Invoke(t, true, "registerCandidate", signer.Account().PublicKey().Bytes())
	}
	// Leave room for GAS distribution at the next block height.
	neo.InvokeWithFee(t, true, native.GASFactor, "transfer", validator.ScriptHash(), voter.ScriptHash(), int64(1234), nil)
	neo.WithSigners(validator, voter).InvokeWithFee(t, true, native.GASFactor, "vote", voter.ScriptHash(), target.Bytes())
	type candidate struct {
		PublicKey string `json:"public_key"`
		Votes     int64  `json:"votes"`
	}
	paged := run("candidates", "--batch-size", "1")
	var rows []candidate
	require.NoError(t, json.Unmarshal(paged, &rows))
	require.ElementsMatch(t, []candidate{{target.StringCompressed(), 1234}, {other.Account().PublicKey().StringCompressed(), 0}}, rows)
	require.JSONEq(t, string(paged), string(run("candidates", "--expand")))
	var first []candidate
	require.NoError(t, json.Unmarshal(run("candidates", "--limit", "1"), &first))
	require.Equal(t, rows[:1], first)
	var state struct {
		Balance   int64  `json:"balance"`
		PublicKey string `json:"public_key"`
	}
	require.NoError(t, json.Unmarshal(run("neo-account", "--account", voter.ScriptHash().StringLE()), &state))
	require.EqualValues(t, 1234, state.Balance)
	require.Equal(t, target.StringCompressed(), state.PublicKey)
	rpc.sessionsLock.Lock()
	open = len(rpc.sessions)
	rpc.sessionsLock.Unlock()
	require.Zero(t, open)
}

// Cross-check both Management iterator paths against the chain's ID index.
func TestRustSdkContractHashes(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	chain, rpc, server := initServerWithInMemoryChainAndServices(t, false, false, false)
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	configFile := filepath.Join(t.TempDir(), "config.toml")
	checkQuery := func(command, flag, value string) string {
		out, err := exec.CommandContext(ctx, cli, "--config", configFile, "--network", server.URL,
			"--format", "json", "blockchain", command, flag, value).CombinedOutput()
		require.NoError(t, err, "%s", out)
		var item struct{ Hash string }
		require.NoError(t, json.Unmarshal(out, &item), "%s", out)
		return item.Hash
	}
	require.Equal(t, "0x"+chain.GetHeaderHash(2).StringLE(), checkQuery("show-block", "--identifier", "2"))
	require.Equal(t, "0x"+chain.GetHeaderHash(2).StringLE(), checkQuery("show-header", "--identifier", "2"))
	contractHash := "0x" + nativehashes.NeoToken.StringLE()
	require.Equal(t, contractHash, checkQuery("show-contract", "--hash", contractHash))

	exportDir := t.TempDir()
	exportOutput, exportErr := exec.CommandContext(ctx, cli, "--config", configFile, "--network", server.URL,
		"blockchain", "export", "--path", exportDir, "--start", "0", "--end", "4", "--batch-size", "2").CombinedOutput()
	require.NoError(t, exportErr, "%s", exportOutput)
	for i := uint32(0); i <= 4; i++ {
		data, err := os.ReadFile(filepath.Join(exportDir, "block_"+strconv.Itoa(int(i))+".json"))
		require.NoError(t, err)
		var block struct {
			Index uint32
			Hash  string
		}
		require.NoError(t, json.Unmarshal(data, &block))
		require.Equal(t, i, block.Index)
		require.Equal(t, "0x"+chain.GetHeaderHash(i).StringLE(), block.Hash)
	}
	type mapping struct {
		ID   int32
		Hash string
	}
	runQuery := func(target any, args ...string) {
		base := []string{"--config", configFile, "--network", server.URL, "--format", "json", "contract"}
		out, err := exec.CommandContext(ctx, cli, append(base, args...)...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		require.NoError(t, json.Unmarshal(out, target), "%s", out)
	}
	var native []mapping
	runQuery(&native, "list-native-contracts")
	require.Len(t, native, len(chain.GetNatives()))
	for i, c := range chain.GetNatives() {
		require.Equal(t, mapping{ID: c.ID, Hash: "0x" + c.Hash.StringLE()}, native[i])
	}
	var byName, byID mapping
	runQuery(&byName, "native", "--name", "neoTOKEN")
	runQuery(&byID, "get", "--id", strconv.Itoa(int(byName.ID)))
	require.Equal(t, contractHash, byID.Hash)
	require.Equal(t, byName, byID)
	read := func(options ...string) []mapping {
		base := []string{"--config", configFile, "--network", server.URL, "--format", "json", "contract", "list"}
		out, err := exec.CommandContext(ctx, cli, append(base, options...)...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		var rows []mapping
		require.NoError(t, json.Unmarshal(out, &rows), "%s", out)
		rpc.sessionsLock.Lock()
		open := len(rpc.sessions)
		rpc.sessionsLock.Unlock()
		require.Zero(t, open, "contract list must release the node session")
		return rows
	}
	rows := read("--batch-size", "2")
	require.Greater(t, len(rows), 2)
	for i, row := range rows {
		require.Positive(t, row.ID)
		if i > 0 {
			require.Greater(t, row.ID, rows[i-1].ID)
		}
		hash, err := chain.GetContractScriptHash(row.ID)
		require.NoError(t, err)
		require.Equal(t, "0x"+hash.StringLE(), row.Hash)
	}
	runQuery(&byID, "get", "--id", strconv.Itoa(int(rows[0].ID)))
	require.Equal(t, rows[0], byID)
	require.Equal(t, rows[:2], read("--limit", "2", "--batch-size", "1"))
	require.Equal(t, rows[:2], read("--limit", "2", "--expand"))
	require.Equal(t, rows, read("--expand"))

	// Nodes without sessions return the expanded values directly. A nil
	// slice may be omitted entirely when the chain has no deployments.
	_, rpc, server = initServerWithInMemoryChainAndServices(t, false, false, true)
	require.Equal(t, rows, read())
	_, rpc, server = initClearServerWithServices(t, false, false, true)
	require.Empty(t, read("--expand"))
	require.Empty(t, read())
}

// Execute the CLI's JSON arguments on-chain in the in-memory test node.
// StdLib.serialize makes the VM's map order, integer and byte layout observable.
func TestRustSdkArguments(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	_, _, server := initServerWithInMemoryChain(t)
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	configFile := filepath.Join(t.TempDir(), "config.toml")
	params := `[{"type":"Map","value":[{"key":"z","value":18446744073709551617},{"key":"a","value":["0x00ff","@0x000102030405060708090a0b0c0d0e0f10111213",{"type":"String","value":"0x01"}]}]}]`
	m := stackitem.NewMap()
	n, ok := new(big.Int).SetString("18446744073709551617", 10)
	require.True(t, ok)
	m.Add(stackitem.Make("z"), stackitem.NewBigInteger(n))
	hash := make([]byte, 20)
	for i := range hash {
		hash[i] = byte(19 - i)
	}
	m.Add(stackitem.Make("a"), stackitem.NewArray([]stackitem.Item{
		stackitem.NewByteArray([]byte{0, 255}), stackitem.NewByteArray(hash), stackitem.Make("0x01"),
	}))
	expected, err := stackitem.Serialize(m)
	require.NoError(t, err)
	for _, cmd := range []string{"call", "invoke"} {
		args := []string{"--config", configFile, "--network", server.URL, "--format", "json", "contract", cmd,
			"--script-hash", "0x" + nativehashes.StdLib.StringLE(), "--method", "serialize", "--params", params}
		if cmd == "invoke" {
			args = append(args, "--test-invoke")
		}
		out, err := exec.CommandContext(ctx, cli, args...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		var res struct {
			State string
			Stack []struct {
				Type  string
				Value []byte
			}
		}
		require.NoError(t, json.Unmarshal(out, &res), "%s", out)
		require.Equal(t, "HALT", res.State)
		require.Len(t, res.Stack, 1)
		require.Equal(t, "ByteString", res.Stack[0].Type)
		require.Equal(t, expected, res.Stack[0].Value)
	}
}

// Exercise native NEP-11 replies on the node's public unit-test fixtures.
func TestRustSdkNFT(t *testing.T) {
	cli := os.Getenv("SDK_TEST_CLI")
	require.NotEmpty(t, cli)
	_, _, server := initServerWithInMemoryChain(t)
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	configFile := filepath.Join(t.TempDir(), "config.toml")
	command := func(args ...string) *exec.Cmd {
		base := []string{"--config", configFile, "--network", server.URL, "--format", "json", "nft"}
		return exec.CommandContext(ctx, cli, append(base, args...)...)
	}
	run := func(args ...string) []byte {
		t.Helper()
		out, err := command(args...).CombinedOutput()
		require.NoError(t, err, "%s", out)
		return out
	}
	owner := testchain.PrivateKeyByID(0).Address()
	type token struct {
		ID      string `json:"token_id"`
		Amount  string
		Display string `json:"amount_display"`
	}
	type collection struct {
		Hash   string `json:"asset_hash"`
		Tokens []token
	}
	type response struct {
		Address  string
		Balances []collection
	}
	var all response
	require.NoError(t, json.Unmarshal(run("list", "--owner", owner), &all))
	require.Equal(t, owner, all.Address)
	require.Len(t, all.Balances, 2)
	for _, example := range []struct{ hash, id, amount, display string }{
		{nnsContractHash, nnsToken1ID, "1", "1"},
		{nfsoContractHash, nfsoToken1ID, "80", "0.80"},
	} {
		var one response
		require.NoError(t, json.Unmarshal(run("list", "--owner", owner, "--detailed", "--contract", example.hash), &one))
		require.Len(t, one.Balances, 1)
		c := one.Balances[0]
		require.Equal(t, "0x"+example.hash, c.Hash)
		require.Equal(t, []token{{ID: "0x" + example.id, Amount: example.amount, Display: example.display}}, c.Tokens)
		var info struct {
			Properties json.RawMessage
			TokenID    string `json:"token_id"`
		}
		require.NoError(t, json.Unmarshal(run("info", "--contract", c.Hash, "--token-id", c.Tokens[0].ID), &info))
		require.Equal(t, c.Tokens[0].ID, info.TokenID)
		if example.hash == nnsContractHash {
			require.JSONEq(t, `{"name":"neo.com","expiration":"lhbLRl0B","admin":null}`, string(info.Properties))
			require.JSONEq(t, string(info.Properties), string(run("metadata", "--contract", c.Hash, "--token-id", "neo.com")))
		}
	}
	var simulation struct {
		DryRun  bool `json:"dry_run"`
		VmState string
	}
	out := run("transfer", "--from", owner, "--to", "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K", "--contract", nnsContractHash, "--token-id", "neo.com", "--dry-run")
	require.NoError(t, json.Unmarshal(out, &simulation))
	require.True(t, simulation.DryRun)
	require.Equal(t, "HALT", simulation.VmState)

	// The NFSO fixture has two decimals and the owner holds 80 base units.
	var fractional struct {
		DryRun     bool `json:"dry_run"`
		VmState    string
		Amount     string
		Display    string `json:"amount_display"`
		Decimals   int
		Parameters []struct {
			Type  string
			Value any
		}
	}
	share := func(amount string) []string {
		return []string{"transfer", "--from", owner, "--to", "NUrPrFLETzoe7N2FLi2dqTvLwc9L2Em84K",
			"--contract", nfsoContractHash, "--token-id", "0x" + nfsoToken1ID, "--amount", amount, "--dry-run"}
	}
	out = run(share("0.05")...)
	require.NoError(t, json.Unmarshal(out, &fractional))
	require.True(t, fractional.DryRun)
	require.Equal(t, "HALT", fractional.VmState)
	require.Equal(t, "0.05", fractional.Display)
	require.Equal(t, "5", fractional.Amount)
	require.Equal(t, 2, fractional.Decimals)
	require.Len(t, fractional.Parameters, 5)
	require.Equal(t, "Integer", fractional.Parameters[2].Type)
	require.Equal(t, "5", fractional.Parameters[2].Value)

	// A fraction can fit the token precision but exceed the holder's share.
	// Only a positive simulation may produce success JSON on stdout.
	rejected, err := command(share("0.81")...).Output()
	var failure *exec.ExitError
	require.ErrorAs(t, err, &failure)
	require.Empty(t, rejected)
	require.Contains(t, string(failure.Stderr), "returned false")

	var unchanged response
	require.NoError(t, json.Unmarshal(run("list", "--owner", owner, "--contract", nfsoContractHash), &unchanged))
	require.Len(t, unchanged.Balances, 1)
	require.Equal(t, []token{{ID: "0x" + nfsoToken1ID, Amount: "80", Display: "0.80"}}, unchanged.Balances[0].Tokens)
}
