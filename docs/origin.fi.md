# Gesso: Renderöijä/Spatiaalinen käyttöliittymä

2D/vektorirenderöijä käyttöliittymälle, joka on suunniteltu
äärettömälle, zoomattavalle kankaalle. Teksti,
kaaviot, live-koodi ja shaderit elävät samassa grafiikkaputkessa.
Mahdollisuus ajaa ilman näyttöä jotta testaaminen on helppoa.

Toteutus Rust -kielellä, mutta myös mahdollisuus käyttää Python-kielen kautta.

Käyttää layouttamiseen drape -kirjastoa.
gesso pohjustaa ja piirtää kankaan, drape laskee rakenteen ja asettelun (< 0.5
ms CPU:lla). Esim. äärettömällä kankaalla yksittäiset kortit/ikkunat voivat
käyttää drapea sisällön dynaamiseen uudelleenasetteluun koon tai semanttisen
zoom-tason muuttuessa.

## Projektin itsensä veto maaliin

Tämä tiedosto on aloitusta varten. Kun olet lukenut sen, etsi sille
paikka projektissa tai sitten poista se.

Vaikka tämä tiedosto on Suomeksi, haluan että käytät Englantia dokumenteissa
joita kirjoitat repositorioon.

Projekti on potentiaalisesti suuri ja tehdään useamman istunnon aikana.
Voisitko järjestää projektin rakenteen siten, että projekti pysyy
järjestyksessä kehityksen aikana? Lisäksi varmista että seuraava istunto
oppii edelliseltä istunnolta. Muista kuitenkin että mikään pelkän muistin
varassa oleva sääntö ei kestä sessiosta toiseen: Jokaiselle rakennesäännölle
tehdään alle sekunnin mekaaninen portti, joka lukee vain repositorion tiedostoja,
ja jokaisen mittarin viereen kirjataan mitä se ei näe.

Minä perinteisesti antaisin kehikon työlle, mutta miellän että he jota
standardit koskee tulee myös tehdä omat standardinsa. Olen myös
kiinnostunut siitä, miten yksinkertaisesti tai hienosti osaat järjestää
tällaisen työprojektin, ja miten se eroaa minun ideoistani.

Perinteisesti olen käyttänyt seuraavaa mallia:

 1. Kartta + Traps (AGENTS.md, max ~1 sivu): Missä mikäkin on,
    2-3 komentoa ja elävä lista jo maksetuista ansoista.
 2. Tarkoitus + speksi ennen koodia: Miksi projekti on olemassa;
    ei-triviaalit aiheet lasketaan/speksataan ensin
    ja esimerkit menevät testeiksi.
 3. Työjono + vikaosoitteet (kanban board + fixme):
    yksi kortti kerrallaan (because + postcondition),
    ja vika saa numeron ennen korjausta.
 4. Miksi-loki + rajattu kaizen (journal): päätösten syyt ja 3-kysymyksen kaizen.
    (mitä opimme tänään, mitä virheitä teimme ja minkä mekanismin ne ansaitsevat, mitä seuraavaksi teemme?)
 5. Portit: git commit:in estävät portit. Kaksi porttia riittää aluksi:
    * viittausportti (jokainen proosassa mainittu tiedostopolku on olemassa)
    * rekisteriportti (kortit / viat / journal pitävät oman muotonsa)
      ja rinnalla sääntö "jokaisen tarkistuksen viereen kirjataan mitä se ei näe"

Olen tästä huolimatta läsnä koko projektin ajan, ja neuvon tai valitsen
teille asioita tarvittaessa.
