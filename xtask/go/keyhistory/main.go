package main

import (
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"log"
	"os"
	"path/filepath"
	"time"

	"github.com/google/uuid"
	"github.com/thelemail/trust/keyhistory"
	"github.com/thelemail/trust/pgp"
	"github.com/thelemail/trust/profile"
)

type fixture struct {
	AccountID           string `json:"accountId"`
	Email               string `json:"email"`
	Passphrase          string `json:"passphrase"`
	Fingerprint         string `json:"fingerprint"`
	PublicKey           string `json:"publicKey"`
	EncryptedPrivateKey string `json:"encryptedPrivateKey"`
	Introduced          string `json:"introduced"`
	Unrelated           string `json:"unrelated"`
}

func introduced(scope uuid.UUID, public string) []byte {
	material, err := pgp.KeyMaterial(public)
	if err != nil {
		log.Fatal(err)
	}
	fp, err := pgp.FingerprintFromArmored(public)
	if err != nil {
		log.Fatal(err)
	}
	sum := sha256.Sum256(material)
	raw, err := keyhistory.Encode(keyhistory.Event{
		ScopeID:       scope,
		Sequence:      1,
		KeyEpoch:      1,
		KeyID:         keyhistory.NewKeyID(scope, fp),
		EventType:     keyhistory.EventIntroduced,
		PublicKeyHash: sum[:],
		ProfileID:     profile.MailClassicV1,
		Payload:       keyhistory.Introduced{PublicKeyBytes: material},
		Authorization: keyhistory.LegacyAuthorization{Kind: keyhistory.AuthorizationLegacyBackfill, Endorsements: []keyhistory.Endorsement{}},
	}, keyhistory.Genesis(scope))
	if err != nil {
		log.Fatal(err)
	}
	return raw
}

func generate(email string, passphrase []byte) (*pgp.Key, string, string) {
	k, err := pgp.Generate(profile.MailClassicV1, "", email, time.Now().Add(-5*time.Minute))
	if err != nil {
		log.Fatal(err)
	}
	public, err := k.ArmorPublic()
	if err != nil {
		log.Fatal(err)
	}
	if err := k.Lock(passphrase); err != nil {
		log.Fatal(err)
	}
	private, err := k.ArmorPrivate()
	if err != nil {
		log.Fatal(err)
	}
	return k, public, private
}

func main() {
	if len(os.Args) != 2 {
		log.Fatal("usage: keyhistory <fixtures dir>")
	}
	account := uuid.New()
	email := "orla@thelemail.test"
	passphrase := uuid.NewString()
	scope := keyhistory.KeyScopeID(account, "external")
	key, public, private := generate(email, []byte(passphrase))
	_, other, _ := generate(email, []byte(passphrase))
	out := fixture{
		AccountID:           account.String(),
		Email:               email,
		Passphrase:          passphrase,
		Fingerprint:         key.Fingerprint(),
		PublicKey:           public,
		EncryptedPrivateKey: private,
		Introduced:          base64.StdEncoding.EncodeToString(introduced(scope, public)),
		Unrelated:           base64.StdEncoding.EncodeToString(introduced(scope, other)),
	}
	raw, err := json.MarshalIndent(out, "", "\t")
	if err != nil {
		log.Fatal(err)
	}
	dir := filepath.Join(os.Args[1], "keyhistory")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		log.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "introduced.json"), append(raw, '\n'), 0o644); err != nil {
		log.Fatal(err)
	}
}
